// Only the native host supplies these JSON arguments. The page gets no IPC binding.
([action, index, text], page, session) => {
  if (location.href !== page || window !== top) return {error: "Page changed"};
  if (action === "scroll") {
    window.scrollBy(0,index);
    return {ok:true};
  }
  const slot = Symbol.for("arco.browser.snapshot");
  const visible = node => {
    const rect = node.getBoundingClientRect();
    return rect.width && rect.height && rect.top < innerHeight && rect.bottom > 0
      && rect.left < innerWidth && rect.right > 0 && getComputedStyle(node).visibility === "visible"
      && !node.closest("[inert],[hidden],[aria-hidden=true]");
  };
  const field = node => node.matches('textarea,input[type=text],input[type=search],input:not([type])')
    && !node.readOnly && !/password|one-time|cc-|secret|token/i.test([node.autocomplete,node.name,node.id].join(" "));
  const label = node => (node.getAttribute("aria-label") || node.placeholder ||
    (node.matches("input,textarea,select") ? "" : node.innerText) || "").slice(0,72);
  const signature = node => JSON.stringify([node.localName,node.type,node.id,node.name,node.href,node.formAction,label(node)]);
  if (action === "snapshot") {
    const controls = [], entries = [];
    let inspected = 0;
    for (const node of document.querySelectorAll("a[href],button,input,textarea,select,[role=button],[role=link]")) {
      if (++inspected > 4000) break;
      if (node.disabled || !visible(node)) continue;
      controls.push({index:entries.length,tag:node.localName,editable:field(node),label:label(node)});
      entries.push({ref:new WeakRef(node),signature:signature(node)});
      if (entries.length === 120) break;
    }
    // Replace the previous snapshot. Detached nodes must not survive just for AI.
    document[slot] = {session,entries};
    const walker = document.createTreeWalker(document.body,NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    let body = "", node;
    let scanned = 0;
    while (body.length < 7000 && (node = walker.nextNode())) {
      if (++scanned > 10000) break;
      const parent = node.parentElement;
      if (!parent || parent.closest("script,style,noscript,textarea,select") || !node.data.trim() || !visible(parent)) continue;
      range.selectNodeContents(node);
      const r = range.getBoundingClientRect();
      if (r.bottom > 0 && r.top < innerHeight) body += node.data.trim().slice(0,7000-body.length)+"\n";
    }
    return {title:document.title.slice(0,256),origin:location.origin,text:body,controls,truncated:inspected > 4000 || scanned > 10000 || entries.length === 120 || body.length >= 7000};
  }
  const snapshot = document[slot];
  const entry = snapshot?.session === session && snapshot.entries[index];
  const node = entry?.ref?.deref();
  if (!node?.isConnected || !visible(node) || node.disabled || signature(node)!==entry.signature)
    return {error:"Control changed. Request a new snapshot."};
  if (node.matches('input[type=password],input[type=file]')) return {error:"Control unavailable"};
  if (action === "click") {
    node.click();
    return {ok:true};
  }
  if (action === "fill" && field(node)) {
    node.focus();
    if (!node.isConnected || !field(node)) return {error:"Field changed"};
    const proto = node instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto,"value").set.call(node,text);
    node.dispatchEvent(new Event("input",{bubbles:true}));
    node.dispatchEvent(new Event("change",{bubbles:true}));
    return {ok:true};
  }
  return {error:"Unsupported action or sensitive field"};
}
