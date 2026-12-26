// The real program over a stand-in for its server, `examples/stand-in.rs`, which has an invented library.

import { execFileSync, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../../../../", import.meta.url));
let built = false;

function build() {
  if (built) return;
  execFileSync("cargo", ["build", "--quiet", "-p", "media-browser-web", "--bins", "--examples"], { cwd: ROOT, stdio: "inherit" });
  built = true;
}

/** The first line of a program's output that fits. */
async function said(program, output, pattern) {
  const text = [];
  for await (const line of createInterface({ input: program[output] })) {
    const found = line.match(pattern);
    if (found) {
      program[output].resume(); // or a full pipe would stop it
      return found[1];
    }
    text.push(line);
  }
  throw new Error(`The program ended:\n${text.join("\n")}`);
}

/** Starts the program in front of the server at `server`, and gives its address. */
export async function program(server) {
  build();
  mkdirSync(join(ROOT, ".tmp"), { recursive: true });
  const folder = mkdtempSync(join(ROOT, ".tmp/web-"));
  const file = join(folder, "web.ron");
  writeFileSync(file, `(listen: "127.0.0.1:0", server_url: "${server}", announce: None, relay: false, tls: None)`);
  const child = spawn(join(ROOT, "target/debug/media-browser-web"), ["--settings", file], { stdio: ["ignore", "ignore", "pipe"] });
  const stop = () => child.kill("SIGKILL");
  process.once("exit", stop);
  const address = `http://${await said(child, "stderr", /listening on (\S+)/)}`;
  rmSync(folder, { recursive: true });
  return { address, close: () => { process.off("exit", stop); stop(); } };
}

/** Starts both, with this many films. `pictures` is a folder with wide-0.jpg to wide-7.jpg and poster-0.jpg to
 *  poster-7.jpg. `order` tells the stand-in what to do, `seen` what it was asked; see `Order` and `Seen` there. */
export async function serve({ tiles = 200, pictures } = {}) {
  build();
  const server = spawn(join(ROOT, "target/debug/examples/stand-in"), [String(tiles), pictures].filter(Boolean),
    { stdio: ["pipe", "pipe", "inherit"] }); // it ends when its input does, so also when this process is gone
  const behind = await said(server, "stdout", /^(http\S+)$/);
  const { address, close } = await program(behind);
  return {
    address,
    seen: async () => (await fetch(`${behind}/test`)).json(),
    async order(order) {
      const answer = await fetch(`${behind}/test`,
        { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(order) });
      if (!answer.ok) throw new Error(await answer.text());
    },
    close() {
      close();
      server.kill();
    },
  };
}
