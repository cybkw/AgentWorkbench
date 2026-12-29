package cn.awok.mobile

import org.json.JSONObject

internal data class LaunchProject(val id: String, val name: String, val hint: String, val pinned: Boolean) {
    val descriptor get() = if (hint.isBlank()) name else "$name · $hint"
}
internal data class LaunchAccount(val id: String, val label: String)
internal data class LaunchAgent(val id: String, val label: String, val accounts: List<LaunchAccount>) {
    val defaultAccount get() = accounts.firstOrNull()?.id.orEmpty()
}

internal data class LaunchOptions(
    val fullAccess: Boolean,
    val projects: List<LaunchProject>,
    val agents: List<LaunchAgent>
) {
    fun search(query: String): List<LaunchProject> {
        val term = query.trim()
        return projects.filter { it.name.contains(term, true) || it.hint.contains(term, true) }
    }

    companion object {
        fun parse(json: JSONObject): LaunchOptions {
            val projects = json.rows("projects") {
                LaunchProject(it.getString("id"), it.getString("name"),
                    it.optString("hint", ""), it.opt("pinned") == true)
            }
            val agents = json.rows("agents") { agent ->
                LaunchAgent(agent.getString("id"), agent.getString("label"),
                    agent.rows("accounts") { LaunchAccount(it.getString("id"), it.getString("label")) })
            }
            return LaunchOptions(json.get("fullAccess") as Boolean, projects, agents)
        }

        private fun <T> JSONObject.rows(key: String, parse: (JSONObject) -> T): List<T> {
            val rows = getJSONArray(key)
            return List(rows.length()) { parse(rows.getJSONObject(it)) }
        }
    }
}

internal data class Creation(
    val requestId: String, val summary: String,
    val status: String = "starting", val id: Long? = null, val message: String = ""
)
