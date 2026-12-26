/**
 * Sync package.json's version from tauri.conf.json (the release source of
 * truth). Run as part of cutting a release: bump tauri.conf.json,
 * then `pnpm run sync-version` before committing the release tag.
 */
import fs from "node:fs";

const confPath = new URL("../src-tauri/tauri.conf.json", import.meta.url);
const pkgPath = new URL("../package.json", import.meta.url);

const conf = JSON.parse(fs.readFileSync(confPath, "utf8"));
const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));

if (pkg.version !== conf.version) {
  pkg.version = conf.version;
  fs.writeFileSync(pkgPath, JSON.stringify(pkg, null, 2) + "\n");
  console.log(`package.json -> ${conf.version}`);
} else {
  console.log(`versions already in sync (${conf.version})`);
}
