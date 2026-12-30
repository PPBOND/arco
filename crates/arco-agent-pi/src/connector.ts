// Register only the local connector selected for this Pi account.
export default function (pi) {
  const config = process.env.ARCO_MCP_CONNECTOR
  delete process.env.ARCO_MCP_CONNECTOR
  if (!config) return
  const { name, command, args } = JSON.parse(config)
  pi.registerMcpServer(name, { command, args, exposure: "direct", timeout: 120 })
}
