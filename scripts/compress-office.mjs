// The pinned server finds each Office engine by filename prefix. Decompress only
// when its importer first opens it. No expanded copy has to live on disk.
import fs from "node:fs";
import path from "node:path";
import { constants, zstdCompressSync } from "node:zlib";

const dist = process.argv[2];
const assets = path.join(dist, "client/assets");
const chunks = fs.readdirSync(dist).filter((name) => name.endsWith(".mjs"));
const engines = fs.readdirSync(assets).filter((name) => name.endsWith("-native.wasm"));
const packedEngines = new Set();
for (const name of chunks) {
  const chunk = path.join(dist, name);
  const source = fs.readFileSync(chunk, "utf8");
  const matches = engines.filter((file) => source.includes(file.replace(/native\.wasm$/, "")));
  if (!matches.length) continue;

  // Restrict the rewrite to BetterOffice's synchronous file URL loader. Stop
  // packaging if a server update changes the loader or combines the chunks.
  const reads = [...source.matchAll(/[\w$]+\.readFileSync\([\w$]+\.fileURLToPath\(([\w$]+)\.href\)\)/g)];
  if (matches.length !== 1 || reads.length !== 1 || packedEngines.has(matches[0])) {
    throw new Error(`Check the Office engine loader in ${name}`);
  }
  const [read, url] = reads[0];
  const file = path.join(assets, matches[0]);
  const bytes = fs.readFileSync(file);
  const packed = zstdCompressSync(bytes, { params: { [constants.ZSTD_c_compressionLevel]: 19 } });
  const unpack = `process.getBuiltinModule("node:zlib").zstdDecompressSync(${read},{maxOutputLength:${bytes.length}})`;
  const load = `(${url}.href.endsWith(".wasm.zst")?${unpack}:${read})`;
  fs.writeFileSync(chunk, source.replace(read, () => load));
  fs.writeFileSync(file + ".zst", packed);
  fs.unlinkSync(file);
  packedEngines.add(matches[0]);
}
if (packedEngines.size !== engines.length) {
  throw new Error("Check the pinned server's Office engine paths");
}
