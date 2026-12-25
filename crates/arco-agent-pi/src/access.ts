// Pi runs every tool right away. This holds each call until Arco has decided about it, also the
// calls that a script or another tool makes. Without an answer the call does not run.
const TITLE = "arco:access"

export default function (pi) {
  // Tells Arco that its answers count.
  pi.on("session_start", (_event, ctx) => ctx.ui.setStatus(TITLE, "on"))
  pi.on("tool_call", async ({ toolName, toolCallId, input }, ctx) => {
    const { path, file_path, command } = input ?? {}
    const paths = [path, file_path].filter((path) => path !== undefined)
    const call = {
      id: toolCallId,
      tool: toolName,
      paths,
      command,
      input: paths.length || command !== undefined ? undefined : JSON.stringify(input)?.slice(0, 2000),
    }
    const answer = await ctx.ui.input(TITLE, JSON.stringify(call), { signal: ctx.signal })
    if (answer !== "allow") return { block: true, reason: answer || "The user did not allow this." }
  })
}
