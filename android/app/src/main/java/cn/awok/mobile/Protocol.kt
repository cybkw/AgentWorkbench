package cn.awok.mobile

import org.json.JSONObject
import java.net.URI
import java.util.UUID

// No data class here. A pairing code must never appear in a generated toString().
internal class Pairing private constructor(
    val host: String, val port: Int, val fingerprint: String, val code: String, val tailscaleAddress: Boolean
) {
    companion object {
        fun parse(value: String): Pairing? = runCatching {
            require(value.length <= 512)
            val uri = URI(value.trim())
            require(uri.scheme == "awok" && uri.rawAuthority == "pair" && uri.rawPath.isEmpty())
            require(uri.rawFragment == null)
            val parts = uri.rawQuery.split('&')
            require(parts.size == 4)
            val args = parts.associate { it.substringBefore('=') to it.substringAfter('=') }
            val host = args.getValue("host")
            val ip = host.split('.').map { field ->
                field.toInt().also { require(it in 0..255 && it.toString() == field) }
            }
            require(ip.size == 4)
            // Address range only. This does not assert that a VPN is connected.
            val tailscaleAddress = ip[0] == 100 && ip[1] in 64..127
            require(ip[0] == 10 || ip[0] == 192 && ip[1] == 168 ||
                ip[0] == 172 && ip[1] in 16..31 || tailscaleAddress)
            val port = args.getValue("port").toInt()
            val fingerprint = args.getValue("pin")
            val code = args.getValue("code")
            require(port in 1..65535 && fingerprint.matches(Regex("[0-9a-f]{64}")))
            require(code.matches(Regex("[0-9a-f]{32,128}")))
            Pairing(host, port, fingerprint, code, tailscaleAddress)
        }.getOrNull()
    }
}

internal data class Session(
    val id: Long, val project: String, val name: String, val agent: String,
    val account: String, val status: String, val revision: String,
    val canFollowUp: Boolean = false
) {
    fun allows(key: String?): Boolean = when (status) {
        "ready" -> key == null
        "blocked" -> key in listOf("up", "down", "enter", "esc")
        "working" -> key == "interrupt" || key == null && canFollowUp
        else -> false
    }
}

internal data class Snapshot(val sessions: List<Session>, val id: Long?, val screen: String) {
    companion object {
        fun parse(json: JSONObject): Snapshot {
            val items = json.getJSONArray("sessions")
            val list = List(items.length()) { index ->
                val row = items.getJSONObject(index)
                Session(
                    row.getLong("id"), row.getString("project"), row.getString("name"),
                    row.getString("agent"), if (row.isNull("account")) "" else row.getString("account"),
                    row.getString("status"), row.getString("revision"), row.opt("canFollowUp") == true
                )
            }
            val id = if (json.isNull("id")) null else json.getLong("id")
            return Snapshot(list, id, json.optString("screen", ""))
        }
    }
}

internal fun validTask(text: String): Boolean = text.isNotBlank() &&
    text.toByteArray().size <= 4096 && text.none { it.isISOControl() || it == '\u2028' || it == '\u2029' } &&
    text.trimStart().first() !in "/!>"

internal fun command(session: Session, text: String = "", key: String? = null): JSONObject {
    require(session.revision.isNotBlank() && session.allows(key))
    require(key != null || validTask(text))
    return JSONObject().apply {
        put("type", when {
            key != null -> "key"
            session.status == "working" -> "followup"
            else -> "send"
        })
        put("id", session.id)
        put("revision", session.revision)
        put("requestId", UUID.randomUUID().toString())
        if (key == null) put("text", text.trim()) else put("key", key)
    }
}
