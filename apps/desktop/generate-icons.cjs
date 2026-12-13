// Generate the native icon sets and browser mark from the approved master.
// Run from apps/desktop as described in docs/desktop.md.
const { readFile, writeFile } = require("node:fs/promises");
const { join } = require("node:path");
const sharp = require("sharp");

const icons = join(__dirname, "src-tauri/icons");
const master = join(__dirname, "icon.png");
const backdrop = "#080c24";
const sizes = new Map();

function png(size) {
  if (!sizes.has(size)) {
    sizes.set(size, sharp(master).resize(size, size).ensureAlpha().png().toBuffer());
  }
  return sizes.get(size);
}

// An ICO directory entry points to one complete RGBA PNG. Zero denotes 256 px.
async function ico(widths) {
  const header = Buffer.alloc(6 + widths.length * 16);
  header.writeUInt16LE(1, 2);
  header.writeUInt16LE(widths.length, 4);
  const images = await Promise.all(widths.map(png));
  let offset = header.length;
  images.forEach((image, i) => {
    const at = 6 + 16 * i;
    header[at] = header[at + 1] = widths[i] % 256;
    header.writeUInt16LE(1, at + 4);
    header.writeUInt16LE(32, at + 6);
    header.writeUInt32LE(image.length, at + 8);
    header.writeUInt32LE(offset, at + 12);
    offset += image.length;
  });
  return Buffer.concat([header, ...images]);
}

function chunk(tag, bytes) {
  const header = Buffer.alloc(8);
  header.write(tag);
  header.writeUInt32BE(bytes.length + 8, 4);
  return Buffer.concat([header, bytes]);
}

async function icns() {
  const formats = { icp4: 16, icp5: 32, icp6: 64, ic07: 128, ic08: 256, ic09: 512, ic10: 1024,
    ic11: 32, ic12: 64, ic13: 256, ic14: 512 };
  const parts = await Promise.all(Object.entries(formats).map(async ([tag, n]) => chunk(tag, await png(n))));
  const toc = chunk("TOC ", Buffer.concat(parts.map(part => part.subarray(0, 8))));
  return chunk("icns", Buffer.concat([toc, ...parts]));
}

async function generate() {
  const { width, height } = await sharp(master).metadata();
  if (width !== height || width < 1024) throw new Error("Use a square PNG of at least 1024 px.");
  const save = (path, bytes) => writeFile(join(icons, path), bytes);
  for (const size of [32, 64, 128]) await save(`${size}x${size}.png`, await png(size));
  await save("128x128@2x.png", await png(256));
  await save("icon.png", await png(512));
  await save("icon.ico", await ico([16, 20, 24, 32, 40, 48, 64, 80, 96, 128, 256]));
  await save("icon.icns", await icns());
  for (const size of [30, 44, 71, 89, 107, 142, 150, 284, 310]) {
    await save(`Square${size}x${size}Logo.png`, await png(size));
  }
  await save("StoreLogo.png", await png(50));

  for (const [density, size] of Object.entries({ mdpi: 48, hdpi: 72, xhdpi: 96, xxhdpi: 144, xxxhdpi: 192 })) {
    const dir = `android/mipmap-${density}`;
    await save(dir + "/ic_launcher.png", await png(size));
    const mask = Buffer.from(`<svg xmlns="http://www.w3.org/2000/svg" width="${size}" height="${size}"><circle cx="50%" cy="50%" r="50%"/></svg>`);
    await save(dir + "/ic_launcher_round.png", await sharp(await png(size))
      .composite([{ input: mask, blend: "dest-in" }]).png().toBuffer());
    // Center the artwork in the adaptive launcher's 72 dp region on a 108 dp canvas.
    const padding = size * 3 / 8;
    await save(dir + "/ic_launcher_foreground.png", await sharp(await png(size * 1.5))
      .extend({ top: padding, bottom: padding, left: padding, right: padding, background: "#00000000" })
      .png().toBuffer());
  }

  // iOS applies the mask itself and requires opaque artwork.
  for (const [points, scales] of [[20, [1, 2, 3]], [29, [1, 2, 3]], [40, [1, 2, 3]],
    [60, [2, 3]], [76, [1, 2]], [83.5, [2]], [512, [2]]]) {
    for (const scale of scales) {
      const image = await sharp(await png(points * scale)).flatten({ background: backdrop }).png().toBuffer();
      const label = points === 512 ? "512" : `${points}x${points}`;
      const name = `ios/AppIcon-${label}@${scale}x`;
      await save(name + ".png", image);
      if (points <= 40 && scale === 2) await save(name + "-1.png", image);
    }
  }
  await writeFile(join(__dirname, "../web/public/favicon.png"), await png(128));
  const banner = join(__dirname, "../../docs/images/arco/arco.svg");
  const svg = await readFile(banner, "utf8");
  const mark = (await png(256)).toString("base64");
  await writeFile(banner, svg.replace(/(<image id="app-icon" [^>]*base64,)[^"]+/, "$1" + mark));
}

generate().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
