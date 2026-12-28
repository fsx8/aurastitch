/**
 * Prints the licence texts of everything compiled into the desktop app and the
 * command-line tool: Rust crates and the packages of the interface. Most of
 * these licences ask for their text to travel with the program.
 *
 * Reads the packages Cargo and pnpm have already downloaded, so run it after a
 * build: node packaging/third-party-licenses.mjs > THIRD_PARTY_LICENSES.txt
 */
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(import.meta.dirname, "..");
const ui = path.join(root, "crates/aurastitch-tauri");
const shipped = ["aurastitch-tauri", "aurastitch-cli"];

const run = (command, args, cwd) =>
  execFileSync(command, args, { cwd, encoding: "utf8", maxBuffer: 1 << 28 });

/** Every licence file of a package, those of bundled C sources included. */
function licenceTexts(dir) {
  const isLicence = /^(licen[cs]e|copying|notice|unlicense|copyright|ofl)/i;
  const files = [];
  const walk = (folder, inside) => {
    for (const entry of fs.readdirSync(folder, { withFileTypes: true })) {
      const full = path.join(folder, entry.name);
      const matches = inside || isLicence.test(entry.name);
      if (entry.isDirectory()) {
        if (!/^(node_modules|tests?|examples|benches)$/.test(entry.name)) walk(full, matches);
      } else if (entry.isFile() && matches && !/\.(rs|c|h|m?js|ts|json|toml)$/.test(entry.name)) {
        files.push(full);
      }
    }
  };
  walk(dir, false);
  return files.map((file) => fs.readFileSync(file, "utf8").replace(/\r\n/g, "\n").trim());
}

const disclaimer = (holders) => `
THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT ${holders} BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.`;
const bsd2 = `Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.
`;
/** For packages that name a licence but do not contain it. */
const standardTexts = {
  MIT: `Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.`,
  "BSD-2-Clause": bsd2 + disclaimer("HOLDER OR CONTRIBUTORS"),
  "BSD-3-Clause": `${bsd2}
3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.
${disclaimer("HOLDER OR CONTRIBUTORS")}`,
};

let program;

function crates() {
  const host = /^host: (.*)$/m.exec(run("rustc", ["-vV"], root))[1];
  const metadata = JSON.parse(
    run("cargo", ["metadata", "--format-version=1", "--locked", "--filter-platform", host], root),
  );
  const packages = new Map(metadata.packages.map((pkg) => [pkg.id, pkg]));
  program = metadata.packages.find((pkg) => pkg.name === shipped[1]);
  const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
  const reached = new Set();
  const visit = (id) => {
    if (reached.has(id)) return;
    reached.add(id);
    for (const dep of nodes.get(id).deps) {
      if (dep.dep_kinds.some((kind) => kind.kind === null)) visit(dep.pkg);
    }
  };
  for (const pkg of metadata.packages) {
    if (pkg.source === null && shipped.includes(pkg.name)) visit(pkg.id);
  }
  return [...reached]
    .map((id) => packages.get(id))
    .filter((pkg) => pkg.source !== null)
    .map((pkg) => ({
      label: `${pkg.name} ${pkg.version}`,
      licence: pkg.license ?? "see text",
      url: pkg.repository ?? `https://crates.io/crates/${pkg.name}`,
      authors: pkg.authors,
      texts: licenceTexts(path.dirname(pkg.manifest_path)),
    }));
}

function interfacePackages() {
  const byLicence = JSON.parse(run("pnpm", ["licenses", "list", "--prod", "--json"], ui));
  return Object.values(byLicence)
    .flat()
    .map((pkg) => ({
      label: `${pkg.name} ${pkg.versions.join(", ")}`,
      licence: pkg.license,
      url: pkg.homepage ?? `https://www.npmjs.com/package/${pkg.name}`,
      texts: pkg.paths.flatMap(licenceTexts),
    }));
}

const everything = [...crates(), ...interfacePackages()].sort((a, b) =>
  a.label < b.label ? -1 : 1,
);
// Texts that other packages contain, for licences too long to repeat above.
const whole = (title) =>
  everything.flatMap((item) => item.texts).find((text) => title.test(text.slice(0, 200)));
standardTexts["Apache-2.0"] = whole(/^\s*Apache License\s+Version 2\.0/);
standardTexts["MPL-2.0"] = whole(/^\s*Mozilla Public License,? Version 2\.0/i);

const unresolved = [];
for (const item of everything) {
  if (item.texts.length > 0) continue;
  const id = Object.keys(standardTexts).find((name) => item.licence.includes(name));
  const by = item.authors?.length ? item.authors.join(", ") : `the authors of ${item.label}`;
  if (id && standardTexts[id]) item.texts = [`Copyright ${by}\n\n${standardTexts[id]}`];
  // CC0 gives up all rights and asks for nothing.
  else if (item.licence !== "CC0-1.0") unresolved.push(`${item.label} (${item.licence})`);
}
if (unresolved.length > 0) {
  console.error(`third-party-licenses: no licence text for ${unresolved.join(", ")}`);
  process.exit(1);
}

const users = new Map();
for (const item of everything) {
  for (const text of new Set(item.texts)) {
    users.set(text, [...(users.get(text) ?? []), item.label]);
  }
}

const line = "=".repeat(78);
const out = [
  "Third-party software in this program, with its licences.",
  `The program itself is under ${program.license}: see LICENSE.`,
  `Its source: ${program.repository}`,
  "",
  ...everything.map((item) => `- ${item.label} (${item.licence}) ${item.url}`),
];
for (const [text, labels] of users) out.push("", line, `Used by: ${labels.join(", ")}`, line, "", text);
process.stdout.write(out.join("\n") + "\n");
