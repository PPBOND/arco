import Foundation
import Security
import CryptoKit

final class DeviceVault: Vault, @unchecked Sendable {
    private let root = URL.applicationSupportDirectory.appending(path: "hosts")
    private let service = "app.arco.controller.v1"

    private func query(_ id: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: service, kSecAttrAccount as String: id,
         kSecAttrSynchronizable as String: false]
    }

    // Only the installation's protected directory indexes cards. Never discover
    // old Keychain entries when the app is reinstalled.
    func ids() -> [String]? {
        do {
            let fm = FileManager.default
            try fm.createDirectory(at: root, withIntermediateDirectories: true,
                                   attributes: [.protectionKey: FileProtectionType.complete])
            var dir = root
            var flags = URLResourceValues()
            flags.isExcludedFromBackup = true
            try dir.setResourceValues(flags)
            return try fm.contentsOfDirectory(atPath: root.path)
                .filter { $0.hasSuffix(".card") }.map { String($0.dropLast(5)) }
        } catch { return nil }
    }

    private func file(_ id: String) -> URL { root.appending(path: id + ".card") }

    private func key(_ id: String, create: Bool) -> SymmetricKey? {
        var attributes = query(id)
        attributes[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(attributes as CFDictionary, &result)
        if status == errSecSuccess, let bytes = result as? Data {
            return SymmetricKey(data: bytes)
        }
        guard create, status == errSecItemNotFound,
              !FileManager.default.fileExists(atPath: file(id).path) else { return nil }
        let key = SymmetricKey(size: .bits256)
        var insert = query(id)
        insert[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        insert[kSecValueData as String] = key.withUnsafeBytes { Data($0) }
        guard SecItemAdd(insert as CFDictionary, nil) == errSecSuccess else { return nil }
        return key
    }

    func load(id: String) -> Data? {
        guard let key = key(id, create: false),
              let bytes = try? Data(contentsOf: file(id)), bytes.count <= 9 * 1024 * 1024,
              let box = try? AES.GCM.SealedBox(combined: bytes) else { return nil }
        return try? AES.GCM.open(box, using: key, authenticating: Data((service + id).utf8))
    }

    func store(id: String, data: Data) -> Bool {
        guard let key = key(id, create: true) else { return false }
        do {
            guard let bytes = try AES.GCM.seal(data, using: key,
                authenticating: Data((service + id).utf8)).combined else { return false }
            try bytes.write(to: file(id), options: [.atomic, .completeFileProtection])
            return true
        } catch { return false }
    }

    func remove(id: String) -> Bool {
        let status = SecItemDelete(query(id) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { return false }
        do {
            try FileManager.default.removeItem(at: file(id))
            return true
        } catch { return false }
    }
}
