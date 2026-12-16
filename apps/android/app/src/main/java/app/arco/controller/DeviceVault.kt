package app.arco.controller

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import app.arco.mobile.Vault
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class DeviceVault(context: Context) : Vault {
    private val root = File(context.noBackupFilesDir, "hosts")
    private val keys by lazy { KeyStore.getInstance("AndroidKeyStore").apply { load(null) } }
    private fun alias(id: String) = "arco.v1.$id"
    private fun file(id: String) = AtomicFile(File(root, "$id.card"))

    override fun ids(): List<String>? = runCatching {
        if (!root.exists() && !root.mkdirs()) return null
        root.list()?.filter { it.endsWith(".card") }?.map { it.removeSuffix(".card") }
    }.getOrNull()

    private fun key(id: String): SecretKey? = keys.getKey(alias(id), null) as? SecretKey

    private fun createKey(id: String): SecretKey {
        check(!file(id).baseFile.exists())
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(KeyGenParameterSpec.Builder(alias(id),
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUnlockedDeviceRequired(true)
            .build())
        return generator.generateKey()
    }

    override fun load(id: String): ByteArray? = runCatching {
        val blob = file(id)
        check(blob.baseFile.length() in 28L..9L * 1024 * 1024)
        val bytes = blob.readFully()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(id) ?: return null, GCMParameterSpec(128, bytes, 0, 12))
        cipher.updateAAD(alias(id).toByteArray())
        cipher.doFinal(bytes, 12, bytes.size - 12)
    }.getOrNull()

    override fun store(id: String, data: ByteArray): Boolean = try {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key(id) ?: createKey(id))
        cipher.updateAAD(alias(id).toByteArray())
        val sealed = cipher.iv + cipher.doFinal(data)
        val blob = file(id)
        val out = blob.startWrite()
        try {
            out.write(sealed)
            out.fd.sync()
            blob.finishWrite(out)
        } catch (e: Exception) {
            blob.failWrite(out)
            throw e
        }
        blob.readFully().contentEquals(sealed)
    } catch (_: Exception) {
        false
    } finally {
        data.fill(0)
    }

    override fun remove(id: String): Boolean = runCatching {
        keys.deleteEntry(alias(id))
        file(id).delete()
        !file(id).baseFile.exists()
    }.getOrDefault(false)
}
