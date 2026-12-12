import assert from 'node:assert/strict';
import { readFile, writeFile, mkdir } from 'node:fs/promises';
import { stripTypeScriptTypes } from 'node:module';
import { fileURLToPath } from 'node:url';

const root = new URL('../../', import.meta.url);
const read = path => readFile(new URL(path, root), 'utf8');
const load = async path => import(`data:text/javascript;base64,${Buffer.from(stripTypeScriptTypes(await read(path))).toString('base64')}`);
const { BUILT_IN_THEMES, TOKEN_VARS,SEED_DEPENDENTS } = await load('apps/web/src/styles/themes.ts');

function rgba(css) {
  css = css.trim();
  if (css === 'transparent') return [0, 0, 0, 0];
  if (/^#[a-f\d]{3,8}$/i.test(css)) {
    let hex=css.slice(1);
    if(hex.length===3||hex.length===4)hex=[...hex].map(v=>v+v).join('');
    assert(hex.length===6||hex.length===8,css);
    if(hex.length===6)hex+='ff';
    return hex.match(/../g).map(v=>parseInt(v,16));
  }
  if (css.startsWith('color-mix(')) {
    const inner = css.slice(10, -1);
    let depth = 0, begin = 0;
    const parts = [];
    for (let i = 0; i < inner.length; i++) {
      if (inner[i] === '(') depth++;
      if (inner[i] === ')') depth--;
      if (inner[i] === ',' && depth === 0) { parts.push(inner.slice(begin, i).trim()); begin = i + 1; }
    }
    parts.push(inner.slice(begin).trim());
    assert.equal(parts[0], 'in srgb');
    const match = /^(.*) ([\d.]+)%$/.exec(parts[1]);
    assert(match, css);
    const a = rgba(match[1]), b = rgba(parts[2]), share = Number(match[2]) / 100;
    const alpha = a[3] * share + b[3] * (1 - share);
    return [...a.slice(0, 3).map((v, i) => alpha ? Math.round((v * a[3] * share + b[i] * b[3] * (1 - share)) / alpha) : 0), Math.round(alpha)];
  }
  const fn = /^(rgb|oklch)\((.*)\)$/.exec(css);
  assert(fn, `Unsupported palette color: ${css}`);
  const [channels, alpha = '1'] = fn[2].split('/').map(s => s.trim());
  const values=channels.split(/\s+/);
  const parts = values.map(parseFloat);
  const opacity = alpha.endsWith('%') ? parseFloat(alpha) / 100 : Number(alpha);
  if (fn[1] === 'rgb') return [...parts.map((v,i)=>Math.round(values[i].endsWith('%')?v*2.55:v)), Math.round(opacity * 255)];
  if(values[0].endsWith('%'))parts[0]/=100;
  const [l, c, h] = parts, angle = h * Math.PI / 180, a = c * Math.cos(angle), b = c * Math.sin(angle);
  const ll = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const mm = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const ss = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const linear = [4.0767416621 * ll - 3.3077115913 * mm + 0.2309699292 * ss, -1.2684380046 * ll + 2.6097574011 * mm - 0.3413193965 * ss, -0.0041960863 * ll - 0.7034186147 * mm + 1.707614701 * ss];
  return [...linear.map(v => Math.round(255 * Math.max(0, Math.min(1, v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055)))), Math.round(opacity * 255)];
}

const locales = {};
for (const locale of ['en', 'zh', 'zh-Hant', 'ja', 'ko', 'es', 'de', 'fr']) {
  const module = await load(`apps/web/src/i18n/${locale}.ts`);
  locales[locale] = module.default ?? module[locale.replace('-', '')] ?? Object.values(module)[0];
  assert(locales[locale] && typeof locales[locale] === 'object', locale);
}

const iconNames = ['search', 'settings', 'square-pen', 'panel-left-close', 'panel-left-open', 'folder-plus', 'folder', 'folder-open', 'list-filter', 'chevron-down', 'chevron-right', 'arrow-up', 'square', 'plus', 'x', 'copy', 'check', 'ellipsis', 'file-search', 'external-link', 'git-branch', 'file-diff', 'square-terminal', 'mic', 'pin', 'archive', 'trash-2', 'unplug', 'bot', 'corner-down-right', 'layers', 'arrow-down', 'refresh-cw', 'image', 'file', 'history', 'git-commit-horizontal', 'arrow-left', 'arrow-right', 'zoom-in', 'zoom-out', 'file-text', 'file-pen', 'folder-input', 'brain', 'globe', 'plug', 'wrench'];
iconNames.push('rotate-ccw','bell','sliders-horizontal','message-square','palette','globe','info','square-arrow-out-up-right');
iconNames.push('circle-alert','circle-check','triangle-alert');
iconNames.push('server', 'corner-down-left', 'file-cog', 'key-round', 'pencil');
iconNames.push('panel-right-close', 'panel-right-open');
iconNames.push('file-key');
iconNames.push('sun', 'moon', 'monitor', 'file-up', 'paintbrush', 'download');
iconNames.push('code', 'eye', 'quote');
iconNames.push('folder-git-2', 'folder-x', 'git-branch-plus');
iconNames.push('git-fork');
iconNames.push('hand','message-square-text','git-diff');
iconNames.push('terminal', 'broadcast', 'reply', 'align-left', 'undo-2', 'ban', 'rectangle-ellipsis');
iconNames.push('lightbulb', 'lock', 'lock-open', 'zap');
iconNames.push('list-todo', 'sparkles');
// Native and web draw the same glyphs: apps/web/src/components/icons.tsx maps each Lucide name the
// app uses to a Phosphor SVG, or to a Lucide glyph drawn at Phosphor's 1.5 stroke.
const iconModule = await read('apps/web/src/components/icons.tsx');
const kebab = name => name.replace(/([a-z0-9])([A-Z])/g, '$1-$2').replace(/([a-zA-Z])(\d)/g, '$1-$2').toLowerCase();
const phosphorFiles = Object.fromEntries([...iconModule.matchAll(/^import (\w+) from "@phosphor-icons\/core\/(\w+\/[\w-]+)\.svg\?raw";$/gm)].map(m => [m[1], m[2]]));
const iconTargets = Object.fromEntries([...iconModule.matchAll(/^export const (\w+)Icon = (phosphor|lucide)\((\w+)(, "mirrored")?\);$/gm)].map(m => [kebab(m[1]), {kind: m[2], ref: m[3], mirrored: Boolean(m[4])}]));
const icons = Object.fromEntries(await Promise.all(iconNames.map(async name => {
  const target = iconTargets[name];
  assert(target, `${name}: missing from icons.tsx`);
  if (target.kind === 'phosphor') {
    assert(phosphorFiles[target.ref], name);
    const svg = (await readFile(new URL(`.orchestra/native-assets/phosphor-core/package/assets/${phosphorFiles[target.ref]}.svg`, root), 'utf8')).trim();
    assert(/^<svg [^>]*viewBox="0 0 256 256" fill="currentColor">[^]*<\/svg>$/.test(svg), name);
    return [name, target.mirrored ? svg.replace(/^(<svg[^>]*>)([^]*)(<\/svg>)$/, '$1<g transform="matrix(-1 0 0 1 256 0)">$2</g>$3') : svg];
  }
  const url = new URL(`.orchestra/native-assets/lucide-react/package/dist/esm/icons/${kebab(target.ref)}.mjs`, root);
  let source = await readFile(url, 'utf8');
  const alias = /export \{ default \} from '\.\/(\w[\w-]*\.mjs)'/.exec(source);
  if (alias) {
    source = await readFile(new URL(alias[1], url), 'utf8');
  }
  const call = /const __iconData = (\{[^]*?\n\});/.exec(source);
  assert(call, name);
  const nodes = JSON.parse(call[1].replace(/(\b\w+):/g, '"$1":').replace(/,\s*([\]}])/g, '$1')).node;
  assert(Array.isArray(nodes), name);
  const escape = s => String(s).replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;');
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${nodes.map(([tag, props]) => `<${tag} ${Object.entries(props).filter(([k]) => k !== 'key').map(([k, v]) => `${k}="${escape(v)}"`).join(' ')}/>`).join('')}</svg>`;
  return [name, svg];
})));
const markSource=await read('apps/web/src/components/ArcoMark.tsx');
icons.arco=markSource.match(/<svg[^]*?<\/svg>/)[0]
  .replace('<svg ','<svg xmlns="http://www.w3.org/2000/svg" ')
  .replace(/aria-hidden className=\{cn\([^]*?\)\}/,'')
  .replace('id={maskId}','id="arco-mask"').replace('mask={`url(#${maskId})`}','mask="url(#arco-mask)"')
  .replace('fillOpacity=','fill-opacity=');
assert(!/[{}]/.test(icons.arco));

const agents = {};
const agentSource = await read('apps/web/src/components/AgentIcon.tsx');
const antigravity = Buffer.from(await readFile(new URL('apps/web/src/assets/antigravity.png', root))).toString('base64');
const marks = Object.fromEntries([...agentSource.matchAll(/function (\w+Mark)\([^]*?(<svg[^]*?<\/svg>)/g)].map(m => [m[1], m[2]]));
for (const [, id, mark] of agentSource.matchAll(/^\s+"?([\w-]+)"?: (\w+Mark),$/gm)) {
  agents[id] = {};
  for (const mode of ['light', 'dark']) {
    let svg = marks[mark].replaceAll('{...props}', '').replaceAll('href={antigravityPng}', `href="data:image/png;base64,${antigravity}"`);
    svg = svg.replace(/className=(?:\{cn\("([^"]*)", className\)\}|"([^"]*)")/g, (_, a, b) => {
      const attrs = {};
      for (let token of (a ?? b).split(' ')) {
        if (token.startsWith('dark:')) { if (mode !== 'dark') continue; token = token.slice(5); }
        const match = /^(fill|stroke)-(current|none|\[#[a-f\d]+\])$/i.exec(token);
        if (match) attrs[match[1]] = match[2] === 'current' ? 'currentColor' : match[2].replace(/[\[\]]/g, '');
      }
      return Object.entries(attrs).map(([k, v]) => `${k}="${v}"`).join(' ');
    }).replace(/\b(strokeWidth|strokeLinecap|strokeLinejoin|fillRule|clipRule)=/g, attr => attr.replace(/[A-Z]/g, c => `-${c.toLowerCase()}`));
    agents[id][mode] = svg.replace('<svg ', '<svg xmlns="http://www.w3.org/2000/svg" ');
    assert(!/[{}]/.test(agents[id][mode]), `${id}: unresolved JSX`);
  }
}
assert.equal(Object.keys(agents).length, 22);
assert.equal(BUILT_IN_THEMES.length, 10);
assert.deepEqual(rgba('color-mix(in srgb, #ffffff 50%, #000000)'), [128, 128, 128, 255]);
assert.deepEqual(rgba('oklch(1 0 0)'), [255, 255, 255, 255]);
const css=await read('apps/web/src/index.css');
const tailwind=await read('.orchestra/native-assets/tailwindcss/package/theme.css');
const variables=source=>Object.fromEntries([...source.matchAll(/--([\w-]+):\s*([^;]+);/g)].map(m=>[m[1],m[2].trim()]));
const defaults=css.slice(css.indexOf(':root {\n  color-scheme: light;'),css.indexOf('@utility surface-glass')).split('@variant dark {');
const colors=(tokens,mode,isDefault=false)=>{
  const vars={...variables(tailwind),...variables(defaults[0]),...(mode==='dark'?variables(defaults[1]):{})};
  const baseVars={...vars};
  for(const [role,names] of Object.entries(TOKEN_VARS)){if(tokens[role])for(const name of names)vars[name.slice(2)]=tokens[role];}
  const resolve=(value,depth=0)=>{assert(depth<20,`Recursive color: ${value}`);return value.replace(/var\(--([\w-]+)\)/g,(_,name)=>{assert(vars[name],name);return resolve(vars[name],depth+1);});};
  const palette=Object.fromEntries(['bgHex',...Object.keys(TOKEN_VARS)].map(role=>[role,rgba(resolve(tokens[role]??vars[TOKEN_VARS[role][0].slice(2)]))]));
  palette.secondaryLabel=rgba(resolve((isDefault?baseVars:vars)['secondary-label']));
  palette.iconMuted=rgba(resolve((isDefault?baseVars:vars)['icon-muted']));
  return palette;
};
const themes = BUILT_IN_THEMES.map(theme => ({...theme, light: colors(theme.light,'light',theme.id==='default'), dark: colors(theme.dark,'dark',theme.id==='default')}));
const syntax={light:{},dark:{}};
const projectSource=await read('apps/web/src/components/ProjectMonogram.tsx');
const projectColors={light:[],dark:[]};
for(const [,light,dark] of projectSource.matchAll(/"text-([\w-]+) dark:text-([\w-]+)"/g)){
  projectColors.light.push(rgba(variables(tailwind)[`color-${light}`]));projectColors.dark.push(rgba(variables(tailwind)[`color-${dark}`]));
}
assert.equal(projectColors.light.length,16);
for(const [,selector,value] of css.matchAll(/([^{}]+)\{\s*color:\s*([^;]+);[^}]*\}/g)){
  const role=/\.hljs-([\w]+)/.exec(selector)?.[1];if(!role)continue;
  const mode=selector.includes('.dark ')?'dark':'light';
  syntax[mode][role]=value.startsWith('var(')?'mutedForeground':rgba(value);
}
syntax.dark={...syntax.light,...syntax.dark};
// File type icons for file links in answers: a common subset of material-icon-theme (MIT), in
// their own colours. A name the subset lacks falls back to the plain file icon.
const materialRoot = '.orchestra/native-assets/material-icon-theme/package/dist/';
const material = JSON.parse(await read(`${materialRoot}material-icons.json`));
const FILE_EXTENSIONS = ['rs', 'ts', 'tsx', 'js', 'jsx', 'mjs', 'cjs', 'json', 'md', 'mdx', 'py', 'go', 'java', 'kt', 'c', 'h', 'cpp', 'cc', 'hpp', 'cs', 'rb', 'php', 'swift', 'sh', 'ps1', 'bat', 'toml', 'yaml', 'yml', 'xml', 'html', 'css', 'scss', 'sql', 'txt', 'log', 'lock', 'svg', 'png', 'jpg', 'jpeg', 'gif', 'webp', 'pdf', 'zip', 'vue', 'svelte', 'lua', 'dart', 'tex', 'proto', 'ini', 'cfg', 'env', 'patch', 'diff', 'csv', 'cmake', 'gradle', 'r', 'scala', 'zig', 'ex', 'hs'];
const FILE_NAMES = ['package.json', 'dockerfile', 'makefile', 'cmakelists.txt', 'readme.md', 'license', '.gitignore', 'agents.md', 'claude.md', 'tsconfig.json', 'pnpm-lock.yaml'];
const fileIcons = {icons: {}, extensions: {}, names: {}, light: {}};
const addIcon = async name => {
  if (fileIcons.icons[name]) return;
  const path = material.iconDefinitions[name]?.iconPath;
  assert(path, `material icon ${name}`);
  const svg = (await read(`${materialRoot}${path}`)).trim();
  assert(svg.startsWith('<svg'), name);
  fileIcons.icons[name] = svg.includes('xmlns=') ? svg : svg.replace('<svg ', '<svg xmlns="http://www.w3.org/2000/svg" ');
};
for (const extension of FILE_EXTENSIONS) {
  const name = material.fileExtensions[extension] ?? material.languageIds[extension];
  assert(name, extension);
  fileIcons.extensions[extension] = name;
  await addIcon(name);
}
const materialNames = Object.fromEntries(Object.entries(material.fileNames).map(([file, name]) => [file.toLowerCase(), name]));
for (const file of FILE_NAMES) {
  const name = materialNames[file];
  assert(name, file);
  fileIcons.names[file] = name;
  await addIcon(name);
}
await addIcon(material.file);
fileIcons.file = material.file;
// Icons too pale for a light page have a darker twin there.
for (const name of Object.keys(fileIcons.icons)) {
  const twin = `${name}_light`;
  if (material.iconDefinitions[twin]) {
    await addIcon(twin);
    fileIcons.light[name] = twin;
  }
}
const target = new URL('assets/', import.meta.url);
await mkdir(target, {recursive: true});
await writeFile(new URL('product.json', target), JSON.stringify({themes, locales, icons, fileIcons, agents,syntax,projectColors,seedDependents:SEED_DEPENDENTS}) + '\n');
console.log(`Synced ${themes.length} palettes, ${Object.keys(locales).length} locales, ${Object.keys(icons).length} icons and ${Object.keys(agents).length} agent marks to ${fileURLToPath(target)}`);
