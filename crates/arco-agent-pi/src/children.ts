// Register each tool server only for the session that received its credential.
export default function (pi) {
  const { ARCO_CHILD_TOOLS_URL: url, ARCO_CHILD_TOOLS_TOKEN: token } = process.env
  // The commands that Pi runs have no use for these.
  delete process.env.ARCO_CHILD_TOOLS_URL
  delete process.env.ARCO_CHILD_TOOLS_TOKEN
  const { ARCO_COMPUTER_URL: computer, ARCO_COMPUTER_TOKEN: access } = process.env
  delete process.env.ARCO_COMPUTER_URL
  delete process.env.ARCO_COMPUTER_TOKEN
  if (computer && access) {
    pi.registerMcpServer("arco-computer", {
      url: computer,
      headers: { Authorization: `Bearer ${access}` },
      exposure: "direct",
      timeout: 120,
    })
  }
  if (!url || !token) return
  pi.registerMcpServer("arco", {
    url,
    headers: { Authorization: `Bearer ${token}` },
    description: "Gives tasks to child sessions of other agents in Arco",
    exposure: "direct",
    timeout: 120,
  })
}
