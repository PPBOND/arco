// Code is a JSON string until the approved top-level document is checked.
async (page, code) => {
  if (window !== top || location.href !== page) return {error: "Page changed"};
  try {
    const AsyncFunction = (async () => {}).constructor;
    let run;
    try {
      run = new AsyncFunction("return (\n" + code + "\n)");
    } catch {
      run = new AsyncFunction(code);
    }
    let timer;
    try {
      const timeout = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("JavaScript timed out")), 8000);
      });
      const value = await Promise.race([run(), timeout]);
      if (location.href !== page) return {error: "Page changed"};
      const data = JSON.stringify({value: value ?? null}, (_, v) =>
        typeof v === "bigint" ? String(v) : v);
      return data.length <= 65536 ? JSON.parse(data) : {error: "JavaScript result exceeds 64 KiB"};
    } finally {
      clearTimeout(timer);
    }
  } catch (error) {
    return {error: String(error).slice(0, 2048)};
  }
}
