// Connects Pi to the child tools of the conversation that Arco started this process for.
export default function (pi) {
  const { ARCO_CHILD_TOOLS_URL: url, ARCO_CHILD_TOOLS_TOKEN: token } = process.env
  // The commands that Pi runs have no use for these.
  delete process.env.ARCO_CHILD_TOOLS_URL
  delete process.env.ARCO_CHILD_TOOLS_TOKEN
  if (!url || !token) return
  pi.registerMcpServer("arco", {
    url,
    headers: { Authorization: `Bearer ${token}` },
    description: "Gives tasks to child sessions of other agents in Arco",
    exposure: "direct",
    timeout: 120,
  })
}
