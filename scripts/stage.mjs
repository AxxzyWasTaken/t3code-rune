// Run inside the pinned checkout so we can use its own packaging rules.
import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import * as Effect from "effect/Effect";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  createStagePatchedDependencies, createStageWorkspaceConfig, pruneCursorSdkBuilds,
  pruneOnnxBindings, resolveFffNativeDependencies,
} from "./build-desktop-artifact.ts";
import { selectCliRuntimeExternalDependencies } from "./lib/cli-external-packages.ts";
import { resolveCatalogDependencies } from "./lib/resolve-catalog.ts";
import root from "../package.json" with { type: "json" };
import server from "../apps/server/package.json" with { type: "json" };

const stage = path.resolve(process.argv[2]);
const platform = { darwin: "mac", win32: "win", linux: "linux" }[process.platform];
const arch = process.arch;
const yaml = createRequire(new URL("../apps/server/package.json", import.meta.url))("yaml");
const dest = (file) => path.join(stage, file);

if (process.argv[3] === "prepare") {
  const workspace = yaml.parse(fs.readFileSync("pnpm-workspace.yaml", "utf8"));
  const resolve = (deps) => resolveCatalogDependencies(deps, workspace.catalog, "apps/server");
  const external = selectCliRuntimeExternalDependencies(resolve(server.dependencies));
  const dependencies = {
    ...external,
    ...resolveFffNativeDependencies(platform, arch, external["@ff-labs/fff-node"]),
  };
  const patchedDependencies = createStagePatchedDependencies(workspace.patchedDependencies, dependencies);
  const config = createStageWorkspaceConfig({
    platform, arch, patchedDependencies, allowBuilds: workspace.allowBuilds,
    overrides: resolve(workspace.overrides),
  });
  fs.writeFileSync(dest("package.json"), JSON.stringify({
    private: true, packageManager: root.packageManager, dependencies,
  }));
  fs.writeFileSync(dest("pnpm-workspace.yaml"), yaml.stringify({ ...config, nodeLinker: "hoisted" }));
  fs.cpSync("patches", dest("patches"), { recursive: true });
} else {
  await Effect.runPromise(Effect.all([
    pruneOnnxBindings(stage, platform, arch), pruneCursorSdkBuilds(stage),
  ]).pipe(Effect.provide(NodeServices.layer)));
  const prebuilds = "node_modules/node-pty/prebuilds";
  for (const entry of fs.readdirSync(dest(prebuilds))) {
    if (entry !== process.platform + "-" + arch) fs.rmSync(dest(prebuilds + "/" + entry), { recursive: true });
  }
  for (const entry of ["package.json", "pnpm-workspace.yaml", "pnpm-lock.yaml", "patches",
    "node_modules/.pnpm", "node_modules/.modules.yaml", "node_modules/.pnpm-workspace-state-v1.json",
    ...fs.globSync("node_modules/**/.bin", { cwd: stage })]) {
    fs.rmSync(dest(entry), { recursive: true, force: true });
  }
  fs.cpSync("apps/server/dist", dest("apps/server/dist"), {
    recursive: true, filter: (file) => !file.endsWith(".map"),
  });
  // The server looks up these three engines by prefix in the web asset directory.
  const assets = dest("apps/server/dist/client/assets");
  fs.mkdirSync(assets, { recursive: true });
  for (const entry of ["docx/dist/generated/edit/docx_edit_bg", "pptx/dist/generated/pptx_wasm_bg",
    "xlsx/dist/generated/xlsx_wasm_bg"]) {
    fs.copyFileSync("apps/server/node_modules/@betteroffice/" + entry + ".wasm",
      path.join(assets, path.basename(entry) + "-native.wasm"));
  }
  const windows = platform === "win";
  const node = dest(windows ? "node.exe" : "node");
  fs.copyFileSync(process.execPath, node);
  fs.chmodSync(node, 0o755);
  fs.copyFileSync(path.resolve(path.dirname(process.execPath), windows ? "." : "..", "LICENSE"),
    dest("NODE-LICENSE"));
}
