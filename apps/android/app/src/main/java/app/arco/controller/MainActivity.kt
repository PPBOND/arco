package app.arco.controller

import android.app.Application
import android.app.KeyguardManager
import android.graphics.BitmapFactory
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.foundation.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.lifecycle.*
import androidx.lifecycle.viewmodel.compose.viewModel
import app.arco.mobile.*
import app.arco.mobile.View
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import androidx.compose.ui.graphics.ImageBitmap
import kotlinx.coroutines.*

class MainActivity : ComponentActivity() {
    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        setContent {
            val model: HostModel = viewModel()
            val dark = isSystemInDarkTheme()
            MaterialTheme(colorScheme = if (dark) darkColorScheme(
                primary = Color(0xFFBDB6FF), surface = Color(0xFF191A1D), onSurface = Color(0xFFF4F4F7),
                surfaceVariant = Color(0xFF2C2D34), outlineVariant = Color(0xFF3C3D46)
            ) else lightColorScheme(
                primary = Color(0xFF5346CD), surface = Color.White, onSurface = Color(0xFF1A1C22),
                surfaceVariant = Color(0xFFF2F3F6), onSurfaceVariant = Color(0xFF686D79), outlineVariant = Color(0xFFE4E6ED)
            )) {
                Surface(Modifier.fillMaxSize()) {
                    Workspace(model) {
                        GmsBarcodeScanning.getClient(this).startScan()
                            .addOnSuccessListener { code -> model.scan(code.rawValue) }
                            .addOnFailureListener { model.notice = tr("无法扫码，请粘贴邀请。","Scanner unavailable. Paste the invitation.") }
                    }
                }
            }
        }
    }
}

class HostModel(app: Application) : AndroidViewModel(app), DefaultLifecycleObserver {
    private val vault = DeviceVault(app)
    private var controller: Controller? = null
    private var reader: Job? = null
    private var resume: Operation.Resume? = null
    private var scanned: String? = null
    var view by mutableStateOf<View?>(null)
        private set
    // What streamed into rows since the last snapshot, by row. Each text is a state of its own, so a
    // batch neither copies the list nor draws any other row again.
    private val live = mutableStateMapOf<String, MutableState<String>>()
    private var seq = 0uL
    fun current(row: Entry) = live[row.id]?.let { row.copy(detail = it.value) } ?: row
    var busy by mutableStateOf(false)
    private var running: Operation? = null
    val loadingEarlier get() = busy && running == Operation.Earlier
    var notice by mutableStateOf("")
    private val drafts = mutableStateMapOf<Triple<String, String, String>, String>()
    private fun address(v: View) = Triple(v.card, v.project, v.thread)
    fun draft(v: View) = drafts[address(v)].orEmpty()
    fun edit(v: View, text: String) { drafts[address(v)] = text }

    init { ProcessLifecycleOwner.get().lifecycle.addObserver(this) }

    override fun onStart(owner: LifecycleOwner) { unlock() }
    override fun onStop(owner: LifecycleOwner) {
        resume = view?.takeIf { it.online }?.let { Operation.Resume(it.card, it.project, it.thread) }
        lock()
    }
    override fun onCleared() {
        ProcessLifecycleOwner.get().lifecycle.removeObserver(this)
        lock()
    }

    private fun lock() {
        controller?.disconnect()
        reader?.cancel()
        controller?.close()
        controller = null
        view = null
        live.clear()
        scanned = null
        notice = ""
        busy = false
    }

    fun hosts() {
        resume = null
        lock()
        unlock()
    }

    fun unlock() {
        if (controller != null || getApplication<Application>().getSystemService(KeyguardManager::class.java).isDeviceLocked) return
        val client = Controller(vault)
        check(client.revision() == 4u)
        controller = client
        reader = viewModelScope.launch {
            while (isActive && controller === client) {
                val batch = withContext(Dispatchers.Default) { client.nextBatch() } ?: break
                if (controller !== client) return@launch
                val before = view
                val snapshot = batch.snapshot
                if (snapshot != null) {
                    snapshot.confirmed?.let { sent ->
                        val scope = Triple(snapshot.card, sent.project, sent.thread)
                        if (drafts[scope] == sent.text) drafts.remove(scope)
                    }
                    view = snapshot
                    live.clear()
                    seq = batch.lastSeq
                    notice = when {
                        snapshot.revoked -> tr("访问已撤销","Access revoked")
                        snapshot.failure == Failure.REVOKE_UNCONFIRMED -> tr("未能确认撤销，请在电脑上移除此设备。","Remove this device on the computer to confirm revocation.")
                        snapshot.failure != null -> failureText(snapshot.failure.toString())
                        else -> ""
                    }
                } else if (before != null && batch.generation == before.generation && batch.firstSeq == seq + 1uL) {
                    val text = live[batch.item]
                        ?: before.items.lastOrNull { it.id == batch.item }?.let { row ->
                            mutableStateOf(row.detail).also { live[row.id] = it }
                        }
                    if (text != null) {
                        text.value += batch.delta
                        seq = batch.lastSeq
                    }
                }
                if (batch.completed) { busy = false }
                if (before == null) {
                    val target = resume
                    resume = null
                    if (scanned != null) scan(scanned)
                    else if (target != null) act(target)
                }
            }
        }
    }

    fun scan(value: String?) {
        scanned = value
        if (view != null && value != null) {
            scanned = null
            act(Operation.Inspect(invitationText(value)))
        }
    }

    fun act(op: Operation) {
        val current = view ?: return
        if (!busy && controller?.submit(current.generation, op) == true) {
            running = op
            busy = true
        } else notice = tr("请等当前操作完成。","Wait for the current action.")
    }
}


private fun tr(zh: String, en: String) = if (java.util.Locale.getDefault().language == "zh") zh else en

// Only inspect text the user explicitly pasted. Never navigate to the linked site.
private fun invitationText(value: String): String {
    val text = value.trim()
    val fragment = text.substringAfter('#', "")
    return if (text.startsWith("https://") && fragment.startsWith("ARCO1.")) fragment else text
}

private fun failureText(code: String) = when (code) {
    "INVALID_OFFER" -> tr("邀请无效或已过期，请重新邀请。", "Try a fresh invitation.")
    "HOST_UNAVAILABLE", "TRANSPORT_CLOSED" -> tr("连接中断，请检查电脑是否在线。", "Check whether your computer is online.")
    "UNTRUSTED_KEY" -> tr("无法验证电脑，请重新配对。", "Couldn’t verify the computer. Pair again.")
    "LOCKED" -> tr("解锁手机后重试。", "Unlock your phone and retry.")
    "BUSY" -> tr("请稍后再试。", "Try again shortly.")
    "PERMISSION_DENIED" -> tr("没有访问权限，请在电脑上确认。", "Check access on your computer.")
    "STALE_VIEW" -> tr("会话已更新，请重新打开。", "Reopen this conversation.")
    "DELIVERY_UNKNOWN" -> tr("发送结果未知，请查看历史。", "Check history before sending again.")
    "UNSUPPORTED_VERSION" -> tr("请更新 Arco。", "Update Arco.")
    "TOO_LARGE" -> tr("内容过大，请在电脑上查看。", "Open this on your computer.")
    "DUPLICATE_HOST" -> tr("这台电脑已在列表中。", "This computer is already in your list.")
    else -> tr("操作未完成，请在电脑上查看。", "Check the result on your computer.")
}

// A row names the failure as the controller does, such as TooLarge.
private fun earlierFailure(code: String): String {
    val why = failureText(code.replace(Regex("(?<=[a-z])(?=[A-Z])"), "_").uppercase(java.util.Locale.ROOT))
    return tr("更早的消息没有加载出来：", "Could not load earlier messages: ") + why
}

private fun friendly(value: String): String = when (value) {
    "Idle" -> tr("空闲", "Idle")
    "Running", "InProgress" -> tr("进行中", "Running")
    "AwaitingInput" -> tr("等待确认", "Needs review")
    "Error", "Failed" -> tr("出错", "Failed")
    "Completed" -> tr("已完成", "Done")
    "Cancelled" -> tr("已取消", "Cancelled")
    "AllowOnce" -> tr("允许一次", "Allow once")
    "AllowAlways" -> tr("始终允许", "Always allow")
    "RejectOnce" -> tr("拒绝", "Deny")
    "RejectAlways" -> tr("始终拒绝", "Always deny")
    else -> value
}

private fun View.projectName() = projects.find { it.id == project }?.title
    ?: project.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')

@Composable
private fun Glyph(icon: Int, label: String? = null, size: Int = 21) {
    Icon(painterResource(icon), label, Modifier.size(size.dp))
}

@Composable
private fun Primary(text: String, icon: Int, enabled: Boolean = true, action: () -> Unit) {
    val colors = MaterialTheme.colorScheme
    Button(onClick = action, enabled = enabled, shape = RoundedCornerShape(17.dp),
        modifier = Modifier.heightIn(min = 54.dp), contentPadding = PaddingValues(horizontal = 26.dp, vertical = 14.dp),
        colors = ButtonDefaults.buttonColors(containerColor = colors.onSurface, contentColor = colors.surface)) {
        Glyph(icon)
        Spacer(Modifier.width(10.dp))
        Text(text, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun Menu(content: @Composable ColumnScope.(dismiss: () -> Unit) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { expanded = true }) { Glyph(R.drawable.more, tr("更多", "More")) }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            content { expanded = false }
        }
    }
}

@Composable
private fun EntryRow(icon: Int, title: String, detail: String, enabled: Boolean, open: () -> Unit, end: @Composable () -> Unit = { Glyph(R.drawable.next, size = 16) }) {
    val colors = MaterialTheme.colorScheme
    Row(Modifier.fillMaxWidth().padding(vertical = 3.dp), verticalAlignment = Alignment.CenterVertically) {
        Row(Modifier.weight(1f).clip(RoundedCornerShape(14.dp)).clickable(enabled = enabled, onClick = open)
            .padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Surface(shape = RoundedCornerShape(13.dp), color = colors.primary.copy(alpha = .09f), contentColor = colors.primary) {
                Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) { Glyph(icon) }
            }
            Column(Modifier.padding(horizontal = 12.dp)) {
                Text(title, fontSize = 16.sp, fontWeight = FontWeight.Medium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                if (detail.isNotBlank()) Text(detail, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        end()
    }
}

@Composable
private fun Workspace(model: HostModel, scan: () -> Unit) {
    val v = model.view
    if (v == null) {
        Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
            Primary(tr("解锁 Arco", "Unlock Arco"), R.drawable.shield, action = model::unlock)
        }
        return
    }
    val colors = MaterialTheme.colorScheme
    var confirmation by remember(v.generation) { mutableStateOf<Pair<String, Operation>?>(null) }
    var files by remember(v.project) { mutableStateOf(false) }
    var compose by remember(v.card, v.project, v.thread) { mutableStateOf(false) }
    val reviewing = v.preview.isNotEmpty() || v.image.isNotEmpty()
    val home = !v.online && v.origin.isEmpty() && v.card.isEmpty()
    val busy = model.busy
    fun back() {
        when {
            busy || !v.online -> model.hosts()
            reviewing -> model.act(Operation.HidePreview)
            compose -> compose = false
            v.thread.isNotEmpty() -> model.act(Operation.Project(v.project))
            v.project.isNotEmpty() -> model.act(Operation.Projects)
            else -> model.hosts()
        }
    }
    BackHandler(!home || busy) { back() }
    confirmation?.let { (label, op) ->
        AlertDialog(onDismissRequest = { confirmation = null },
            title = { Text(label) }, text = { Text(listOf(v.host, v.projectName()).filter { it.isNotBlank() }.joinToString(" · ")) },
            confirmButton = { Button(onClick = { confirmation = null; model.act(op) }) { Text(tr("确认", "Confirm")) } },
            dismissButton = { TextButton(onClick = { confirmation = null }) { Text(tr("取消", "Cancel")) } })
    }
    if (files) FileDialog({ files = false }) { path, diff ->
        files = false
        model.act(Operation.Preview(path, diff))
    }
    Column(Modifier.fillMaxSize().safeDrawingPadding().imePadding().padding(horizontal = 18.dp)) {
        Row(Modifier.fillMaxWidth().heightIn(min = 66.dp), verticalAlignment = Alignment.CenterVertically) {
            if (home && !busy) {
                Image(painterResource(R.mipmap.ic_launcher_round), null, Modifier.size(36.dp))
                Text("Arco", Modifier.padding(start = 8.dp), fontWeight = FontWeight.Bold, fontSize = 23.sp)
                Spacer(Modifier.weight(1f))
                Glyph(R.drawable.shield, size = 15)
                Text(tr("端到端加密", "End-to-end encrypted"), Modifier.padding(start = 5.dp), style = MaterialTheme.typography.labelSmall, color = colors.onSurfaceVariant)
            } else {
                IconButton(onClick = ::back) { Glyph(R.drawable.back, tr("返回", "Back")) }
                Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                    val title = when {
                        !v.online -> tr("添加设备", "Add device")
                        reviewing -> tr("文件预览", "File preview")
                        compose -> tr("新会话", "New conversation")
                        v.thread.isNotEmpty() -> v.title
                        v.project.isNotEmpty() -> v.projectName()
                        else -> v.host
                    }
                    Text(title, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (v.online) Text(when {
                        v.project.isEmpty() -> tr("已连接", "Connected")
                        v.thread.isEmpty() -> v.host
                        else -> v.host + " / " + v.projectName()
                    }, color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                if (v.online) Menu { close ->
                    if (v.project.isNotEmpty()) DropdownMenuItem(text = { Text(tr("文件与差异", "Files and changes")) }, enabled = !busy,
                        onClick = { close(); files = true })
                    DropdownMenuItem(text = { Text(tr("切换电脑", "Switch computer")) }, onClick = { close(); model.hosts() })
                    DropdownMenuItem(text = { Text(tr("撤销此设备权限", "Revoke this device"), color = colors.error) }, enabled = !busy,
                        onClick = { close(); confirmation = tr("撤销此设备的访问权限？", "Revoke access on this device?") to Operation.Revoke })
                } else Spacer(Modifier.width(48.dp))
            }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth().height(2.dp))
        if (model.notice.isNotEmpty()) Text(model.notice, Modifier.padding(vertical = 8.dp), color = colors.error)
        when {
            !v.online -> HostPicker(v, model, scan) { confirmation = it }
            reviewing -> Review(v)
            else -> Conversation(v, model, compose, { compose = true }, { files = true }) { confirmation = it }
        }
    }
}

@Composable
private fun FileDialog(close: () -> Unit, open: (String, Boolean) -> Unit) {
    var path by remember { mutableStateOf("") }
    AlertDialog(onDismissRequest = close, title = { Text(tr("查看文件", "Inspect files")) }, text = {
        OutlinedTextField(path, { path = it }, singleLine = true, label = { Text(tr("项目内路径", "Path in project")) })
    }, confirmButton = {
        Button(onClick = { open(path, false) }, enabled = path.isNotBlank()) { Text(tr("打开", "Open")) }
    }, dismissButton = {
        TextButton(onClick = close) { Text(tr("取消", "Cancel")) }
        TextButton(onClick = { open(path, true) }, enabled = path.isNotBlank()) { Text(tr("差异", "Diff")) }
    })
}

@Composable
private fun HostPicker(v: View, model: HostModel, scan: () -> Unit, confirm: (Pair<String, Operation>) -> Unit) {
    val colors = MaterialTheme.colorScheme
    var renaming by remember { mutableStateOf<Entry?>(null) }
    var paste by remember { mutableStateOf(false) }
    if (paste) {
        var offer by remember { mutableStateOf("") }
        AlertDialog(onDismissRequest = { paste = false }, title = { Text(tr("粘贴邀请", "Paste invitation")) },
            text = { OutlinedTextField(offer, {
                offer = invitationText(it).take(2049)
                if (offer.trim().startsWith("ARCO1.") && offer.length > 40) {
                    model.scan(offer)
                    paste = false
                }
            }, singleLine = true, visualTransformation = PasswordVisualTransformation(), placeholder = { Text(tr("长按粘贴", "Touch and hold to paste")) }) },
            confirmButton = { TextButton(onClick = { paste = false; model.scan(offer) }, enabled = offer.isNotBlank()) { Text(tr("继续", "Next")) } },
            dismissButton = { TextButton(onClick = { paste = false }) { Text(tr("取消", "Cancel")) } })
    }
    renaming?.let { host ->
        var name by remember(host.id) { mutableStateOf(host.title) }
        AlertDialog(onDismissRequest = { renaming = null }, title = { Text(tr("重命名电脑", "Rename computer")) },
            text = { OutlinedTextField(name, { name = it.take(64) }, singleLine = true) },
            confirmButton = { Button(onClick = { renaming = null; model.act(Operation.Rename(host.id, name.trim())) }, enabled = name.isNotBlank()) { Text(tr("保存", "Save")) } },
            dismissButton = { TextButton(onClick = { renaming = null }) { Text(tr("取消", "Cancel")) } })
    }
    if (v.origin.isNotEmpty() || v.card.isNotEmpty()) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(top = 72.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(18.dp)) {
            Surface(color = colors.primary.copy(alpha = .1f), contentColor = colors.primary, shape = RoundedCornerShape(22.dp)) {
                Box(Modifier.size(74.dp), contentAlignment = Alignment.Center) { Glyph(R.drawable.shield, size = 35) }
            }
            val verifying = v.fingerprint.isNotEmpty()
            Text(when {
                verifying -> tr("在电脑上确认", "Confirm on your computer")
                v.card.isEmpty() -> tr("连接这台电脑？", "Connect to this computer?")
                else -> v.host.ifEmpty { tr("正在连接", "Connecting") }
            }, fontWeight = FontWeight.SemiBold, fontSize = 25.sp)
            Text(v.origin.removePrefix("https://"), color = colors.onSurfaceVariant)
            if (verifying) {
                Text(tr("核对两端的数字和字母，完全一致再允许。", "Only approve if both screens show the same code."), textAlign = TextAlign.Center)
                Text(v.fingerprint, fontFamily = FontFamily.Monospace, color = colors.primary, fontSize = 20.sp, textAlign = TextAlign.Center)
            } else if (v.card.isEmpty()) Primary(tr("连接", "Connect"), R.drawable.next, !model.busy) { model.act(Operation.Pair) }
            if (!model.busy && v.card.isNotEmpty()) Primary(tr("重新连接", "Retry"), R.drawable.device) { model.act(Operation.Select(v.card)) }
        }
        return
    }
    val first = v.hosts.isEmpty()
    LazyColumn(Modifier.fillMaxWidth(), contentPadding = PaddingValues(bottom = 32.dp)) {
        if (!first) {
            item { Heading(tr("我的电脑", "My computers")) }
            items(v.hosts, key = { it.id }) { host ->
                val locked = host.title == "Locked" && host.detail == "Forget and pair again"
                EntryRow(R.drawable.device, if (locked) tr("无法解锁", "Locked") else host.title,
                    when {
                        locked -> tr("请移除后重新配对", "Forget and pair again")
                        host.detail.startsWith("Pending") -> tr("等待配对 · 点击重试", "Pending · Retry")
                        else -> host.detail.substringBefore(" · ").removePrefix("https://")
                    }, !locked && !model.busy, { model.act(Operation.Select(host.id)) }) {
                    Menu { close ->
                        if (!locked) DropdownMenuItem(text = { Text(tr("重命名", "Rename")) }, onClick = { close(); renaming = host })
                        DropdownMenuItem(text = { Text(tr("从手机移除", "Forget locally"), color = colors.error) }, onClick = {
                            close()
                            confirm(tr("移除 " + host.title + "？电脑上的授权会保留。", "Forget " + host.title + "? Access remains active on the computer.") to Operation.Forget(host.id))
                        })
                    }
                }
            }
            item { HorizontalDivider(Modifier.padding(vertical = 16.dp)) }
        }
        item {
            Column(Modifier.fillMaxWidth().padding(top = if (first) 78.dp else 12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                if (first) {
                    Surface(shape = RoundedCornerShape(25.dp), color = colors.primary.copy(alpha = .09f), contentColor = colors.primary) {
                        Box(Modifier.size(82.dp), contentAlignment = Alignment.Center) { Glyph(R.drawable.scan, size = 43) }
                    }
                    Spacer(Modifier.height(24.dp))
                }
                Text(if (first) tr("连接你的电脑", "Connect your computer") else tr("添加设备", "Add device"),
                    fontSize = if (first) 28.sp else 20.sp, fontWeight = FontWeight.SemiBold)
                Text(tr("在 Windows 版 Arco 中打开「设置 → 远程访问 → 添加设备」，然后扫描二维码。",
                        "In Arco for Windows, open Settings → Remote access → Add device, then scan the QR code."),
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 16.dp), textAlign = TextAlign.Center, color = colors.onSurfaceVariant, fontSize = 15.sp, lineHeight = 23.sp)
                Spacer(Modifier.height(10.dp))
                Primary(tr("扫一扫", "Scan QR code"), R.drawable.scan, !model.busy, scan)
                TextButton(onClick = { paste = true }, enabled = !model.busy) {
                    Glyph(R.drawable.clip, size = 17)
                    Text(tr("粘贴邀请", "Paste invitation"), Modifier.padding(start = 7.dp))
                }
            }
        }
    }
}

@Composable
private fun Heading(text: String) {
    Text(text, Modifier.padding(top = 18.dp, bottom = 12.dp), fontSize = 25.sp, fontWeight = FontWeight.SemiBold)
}

@Composable
private fun Review(v: View) {
    LazyColumn {
        item {
            if (v.image.isNotEmpty()) {
                val image by produceState<ImageBitmap?>(null, v.image) {
                    value = withContext(Dispatchers.Default) {
                        val bytes = v.image
                        val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
                        if (opts.outWidth <= 0 || opts.outHeight <= 0 || opts.outWidth > 32768 || opts.outHeight > 32768)
                            return@withContext null
                        while ((opts.outWidth / opts.inSampleSize.coerceAtLeast(1) + 1).toLong() *
                            (opts.outHeight / opts.inSampleSize.coerceAtLeast(1) + 1) > 2_000_000) {
                            opts.inSampleSize = opts.inSampleSize.coerceAtLeast(1) * 2
                        }
                        opts.inJustDecodeBounds = false
                        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)?.asImageBitmap()
                    }
                }
                image?.let { Image(it, tr("文件预览", "File preview")) } ?: Text(tr("正在加载或图片不受支持", "Loading or unsupported image"))
            }
            Text(v.preview)
        }
    }
}


@Composable
private fun Quoted(detail: String) {
    var expanded by remember { mutableStateOf(false) }
    val colors = MaterialTheme.colorScheme
    TextButton(onClick = { expanded = !expanded }) {
        Text(tr("已带上之前的对话", "Includes the earlier conversation"), color = colors.onSurfaceVariant)
        Glyph(R.drawable.down, size = 16)
    }
    if (expanded) SelectionContainer {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            detail.split('\u001e').forEach { quote ->
                val who = quote.substringBefore('\u001f', "").ifEmpty { tr("你", "You") }
                Text(who + tr("：", ": ") + quote.substringAfter('\u001f'), color = colors.onSurfaceVariant,
                    style = MaterialTheme.typography.bodyMedium)
            }
        }
    }
}

@Composable
private fun Takeover(detail: String) {
    val colors = MaterialTheme.colorScheme
    val model = detail.substringAfter(" · ", "")
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        HorizontalDivider(Modifier.weight(1f), color = colors.outlineVariant)
        Text(detail.substringBefore(" · ") + tr(" 已接手", " took over") + if (model.isEmpty()) "" else " · " + model,
            Modifier.widthIn(max = 260.dp).padding(horizontal = 10.dp), textAlign = TextAlign.Center,
            style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
        HorizontalDivider(Modifier.weight(1f), color = colors.outlineVariant)
    }
}

@Composable
private fun ColumnScope.Conversation(v: View, model: HostModel, compose: Boolean, newChat: () -> Unit, files: () -> Unit, confirm: (Pair<String, Operation>) -> Unit) {
    val colors = MaterialTheme.colorScheme
    val busy = model.busy
    val list = key(v.card, v.project, v.thread, compose) { rememberLazyListState() }
    var agent by remember(v.card, v.project) { mutableStateOf(v.agents.singleOrNull()?.id.orEmpty()) }
    val offersEarlier = v.older && v.items.firstOrNull()?.title != "EarlierFailed"
    // The list holds on to its first visible row. That is the button when earlier messages are asked
    // for, so the first message on screen is held in its place instead.
    val top = remember(list) { arrayOfNulls<String>(1) }
    SideEffect {
        val first = v.items.firstOrNull()?.id
        if (top[0] != null && top[0] != first) {
            val at = v.items.withIndex().associate { it.value.id to it.index }
            val held = list.layoutInfo.visibleItemsInfo.firstOrNull { at[it.key] != null }
            if (held != null) list.requestScrollToItem(v.attempts.size + (if (offersEarlier) 1 else 0) + at.getValue(held.key as String), -held.offset)
        }
        top[0] = first
    }
    LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(bottom = 16.dp)) {
        items(v.attempts, key = { "attempt:" + it.id }) { attempt ->
            Text(tr("发送结果待确认，请先查看记录。", "Check history before sending again."), color = colors.error)
            Row {
                if (attempt.title in listOf("threads.start", "threads.send")) TextButton(onClick = { model.act(Operation.Recover(attempt.id)) }) { Text(tr("查回执", "Check receipt")) }
                TextButton(onClick = { confirm(tr("丢弃恢复记录？", "Discard recovery record?") to Operation.Discard(attempt.id)) }) { Text(tr("丢弃", "Discard")) }
            }
        }
        if (v.project.isEmpty()) {
            item { Heading(tr("项目", "Projects")) }
            if (v.projects.isEmpty()) item { Text(tr("电脑上暂无可用项目", "No projects available"), color = colors.onSurfaceVariant) }
            items(v.projects, key = { it.id }) { p ->
                EntryRow(R.drawable.folder, p.title, tr(p.detail + " 个会话", p.detail + " conversations"), !busy,
                    { model.act(Operation.Project(p.id)) })
            }
        } else if (v.thread.isEmpty()) {
            if (compose) {
                item { Heading(tr("选择助手", "Choose an agent")) }
                if (v.agents.isEmpty()) item { Text(tr("请先在电脑上安装助手。", "Install an agent on your computer first.")) }
                items(v.agents, key = { it.id }) { a ->
                    EntryRow(R.drawable.chat, a.title, "", !busy, { agent = a.id }) {
                        RadioButton(selected = agent == a.id, onClick = { agent = a.id })
                    }
                }
            } else {
                item { Row(verticalAlignment = Alignment.CenterVertically) {
                    Heading(tr("最近会话", "Conversations"))
                    Spacer(Modifier.weight(1f))
                    TextButton(enabled = !busy, onClick = newChat) { Glyph(R.drawable.plus, size = 17); Text(tr("新会话", "New chat")) }
                } }
                if (v.threads.isEmpty()) item { Text(tr("还没有会话", "No conversations yet"), color = colors.onSurfaceVariant) }
                items(v.threads, key = { it.id }) { t ->
                    EntryRow(R.drawable.chat, t.title.ifBlank { tr("未命名会话", "Untitled") },
                        t.detail.split(" · ").joinToString(" · ") { friendly(it) }, !busy, { model.act(Operation.Open(t.id)) })
                }
                if (v.moreThreads) item { TextButton(onClick = { model.act(Operation.MoreThreads) }) { Text(tr("加载更多", "More")) } }
            }
        } else {
            if (offersEarlier) item { TextButton(enabled = !busy, onClick = { model.act(Operation.Earlier) }) {
                Text(if (model.loadingEarlier) tr("正在加载更早的消息…", "Loading earlier messages…") else tr("更早的消息", "Earlier messages"))
            } }
            items(v.items, key = { it.id }) { entry ->
                val row = model.current(entry)
                when (row.title) {
                    "You" -> Box(Modifier.fillMaxWidth().padding(vertical = 6.dp), contentAlignment = Alignment.CenterEnd) {
                        Surface(Modifier.fillMaxWidth(.88f).wrapContentWidth(Alignment.End), color = colors.surfaceVariant,
                            shape = RoundedCornerShape(20.dp, 20.dp, 6.dp, 20.dp)) {
                            SelectionContainer { Text(row.detail, Modifier.padding(horizontal = 15.dp, vertical = 11.dp)) }
                        }
                    }
                    "Agent", "Plan" -> SelectionContainer { Text(row.detail, Modifier.padding(vertical = 6.dp), lineHeight = 25.sp) }
                    "Turn" -> if (row.detail != "EndTurn") Text(friendly(row.detail), style = MaterialTheme.typography.bodySmall, color = colors.onSurfaceVariant)
                    "Reasoning" -> {
                        var expanded by remember { mutableStateOf(false) }
                        TextButton(onClick = { expanded = !expanded }) { Text(tr("思考过程", "Reasoning")); Glyph(R.drawable.down, size = 16) }
                        if (expanded) Text(row.detail, color = colors.onSurfaceVariant)
                    }
                    "Quoted" -> Quoted(row.detail)
                    "Takeover" -> Takeover(row.detail)
                    "EmptyPart" -> Text(tr("这一段没有消息", "No messages in this part"), color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                    "GonePart" -> Text(tr("这一段的记录已经不在了", "The record of this part is gone"), color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                    "EarlierFailed" -> Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(if (model.loadingEarlier) tr("正在加载更早的消息…", "Loading earlier messages…") else earlierFailure(row.detail),
                            Modifier.weight(1f), color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                        TextButton(enabled = !busy, onClick = { model.act(Operation.Earlier) }) { Text(tr("重试", "Retry")) }
                    }
                    else -> Text(row.detail.split(" · ").joinToString(" · ") { friendly(it) },
                        color = colors.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                }
            }
            items(v.queue, key = { "queue:" + it.id }) { q ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(tr("排队中", "Queued") + " · " + q.detail, Modifier.weight(1f), color = colors.onSurfaceVariant)
                    TextButton(enabled = !busy, onClick = { model.act(Operation.CancelQueued(q.id)) }) { Text(tr("取消", "Cancel")) }
                }
            }
            items(v.approvals, key = { "approval:" + it.id }) { approval ->
                Action(v, approval) { label, op -> confirm(label to op) }
            }
        }
    }
    if (v.thread.isNotEmpty()) {
        LaunchedEffect(v.thread) { if (list.layoutInfo.totalItemsCount > 0) list.scrollToItem(list.layoutInfo.totalItemsCount - 1) }
        if (list.canScrollForward) {
            val scope = rememberCoroutineScope()
            TextButton(modifier = Modifier.align(Alignment.CenterHorizontally), onClick = { scope.launch { list.scrollToItem((list.layoutInfo.totalItemsCount - 1).coerceAtLeast(0)) } }) {
                Glyph(R.drawable.down, size = 16)
                Text(if (v.approvals.isEmpty()) tr("最新消息", "Latest") else tr("待确认", "Needs review") + " · " + v.approvals.size)
            }
        }
    }
    if (v.thread.isNotEmpty() || compose) {
        val text = model.draft(v)
        val canSend = !busy && text.isNotBlank() && (v.thread.isNotEmpty() || agent.isNotEmpty())
        Surface(modifier = Modifier.padding(bottom = 12.dp), shape = RoundedCornerShape(22.dp),
            border = BorderStroke(1.dp, colors.outlineVariant), shadowElevation = 2.dp) {
            Column(Modifier.padding(9.dp)) {
                BasicTextField(text, { model.edit(v, it) }, maxLines = 5, modifier = Modifier.fillMaxWidth().padding(9.dp),
                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.onSurface), cursorBrush = SolidColor(colors.primary),
                    decorationBox = { inner ->
                        if (text.isEmpty()) Text(tr("发消息，或描述一个任务…", "Send a message or describe a task…"), color = colors.onSurfaceVariant)
                        inner()
                    })
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(enabled = !busy, onClick = files) { Glyph(R.drawable.file, tr("查看文件", "Inspect files")) }
                    Text(if (compose) v.agents.find { it.id == agent }?.title.orEmpty() else v.host,
                        Modifier.weight(1f), style = MaterialTheme.typography.labelMedium, color = colors.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (v.steer && text.isNotBlank()) TextButton(enabled = !busy, onClick = { model.act(Operation.Send(text, true)) }) { Text(tr("补充", "Steer")) }
                    if (v.turn.isNotEmpty()) TextButton(enabled = !busy, onClick = { confirm(tr("停止当前任务？", "Stop this turn?") to Operation.Interrupt(v.turn)) }) { Text(tr("停止", "Stop"), color = colors.error) }
                    FilledIconButton(enabled = canSend, onClick = {
                        model.act(if (v.thread.isEmpty()) Operation.Start(agent, text) else Operation.Send(text, false))
                    }, colors = IconButtonDefaults.filledIconButtonColors(containerColor = colors.onSurface, contentColor = colors.surface)) {
                        Glyph(R.drawable.send, tr("发送", "Send"))
                    }
                }
            }
        }
    }
}

@Composable
private fun Action(v: View, action: Approval, confirm: (String, Operation) -> Unit) {
    val answers = remember(action.id) { mutableStateMapOf<String, List<String>>() }
    val colors = MaterialTheme.colorScheme
    Surface(modifier = Modifier.fillMaxWidth(), shape = RoundedCornerShape(18.dp), border = BorderStroke(1.dp, colors.outlineVariant)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(9.dp)) {
            val heading = if (action.suggested) tr("从正文识别 · 可选回复", "Suggested replies") else tr("等待确认", "Needs review")
            Text(heading + " · " + v.host + " · " + v.projectName(), style = MaterialTheme.typography.labelMedium, color = colors.primary)
            if (!action.suggested) Text(action.title, fontWeight = FontWeight.SemiBold)
            if (action.detail.isNotBlank()) Text(action.detail, style = MaterialTheme.typography.bodyMedium)
            action.permissions.forEach { p ->
                val kind = friendly(p.detail)
                val label = if (p.title in listOf("Allow once", "Always allow", "Deny", "Reject") || p.title == kind) kind else p.title + " · " + kind
                FilledTonalButton(onClick = { confirm(p.title + " · " + kind, Operation.Respond(action.id, p.id, emptyMap())) },
                    colors = ButtonDefaults.filledTonalButtonColors(containerColor = colors.surfaceVariant,
                        contentColor = if (p.detail.startsWith("Reject")) colors.error else colors.primary)) { Text(label) }
            }
            action.questions.forEach { q ->
                Text(q.text)
                val selected = answers[q.id].orEmpty()
                q.choices.forEach { c ->
                    FilterChip(selected = c.id in selected, onClick = {
                        answers[q.id] = if (!q.multiple) listOf(c.id) else if (c.id in selected) selected - c.id else selected + c.id
                    }, label = { Text(c.title + " " + c.detail) })
                }
                if (q.freeText) OutlinedTextField(selected.singleOrNull().orEmpty(), { answers[q.id] = listOf(it) }, label = { Text(tr("回答", "Answer")) })
            }
            if (action.questions.isNotEmpty()) Button(enabled = !action.suggested || !answers["reply"]?.singleOrNull().isNullOrBlank(), onClick = {
                confirm(if (action.suggested) tr("发送回复？", "Send reply?") else tr("提交回答？", "Submit answers?"), Operation.Respond(action.id, null, answers.toMap()))
            }) { Text(if (action.suggested) tr("发送回复", "Send reply") else tr("提交回答", "Submit answers")) }
            if (action.suggested) TextButton(onClick = { confirm(tr("忽略建议？", "Dismiss suggestions?"), Operation.DismissReply(action.id)) }) { Text(tr("忽略", "Dismiss")) }
        }
    }
}
