// Seal public interop requests inside a real browser. Only fixture resources are served.
const fs = require("node:fs");
const path = require("node:path");
const { chromium } = require("playwright");

async function run() {
  const dist = process.argv[2];
  const requests = JSON.parse(fs.readFileSync(0, "utf8"));
  const browser = await chromium.launch({ headless: true, channel: process.env.CT1_BROWSER_CHANNEL });
  try {
    const page = await browser.newPage();
    const origin = "http://127.0.0.1";
    await page.route("**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      if (url.pathname === "/") return route.fulfill({ contentType: "text/html", body: "<!doctype html>" });
      const files = {
        "/web_vectors.js": "text/javascript",
        "/web_vectors_bg.wasm": "application/wasm",
      };
      if (!Object.hasOwn(files, url.pathname)) return route.abort();
      return route.fulfill({ path: path.join(dist, url.pathname.slice(1)), contentType: files[url.pathname] });
    });
    await page.goto(origin);
    const result = await page.evaluate(async (items) => {
      const wasm = await import("/web_vectors.js");
      await wasm.default();
      if (items.receive) {
        for (const hex of items.receive) {
          wasm.receive_portable_wallet_record(Uint8Array.from(hex.match(/../g), (b) => parseInt(b, 16)));
        }
        return Array.from(wasm.send_portable_wallet_record(), (b) => b.toString(16).padStart(2, "0")).join("");
      }
      return items.map(({ address, index, amount, memo }) => {
        const bytes = Uint8Array.from(memo.match(/../g) || [], (b) => parseInt(b, 16));
        const wire = wasm.send_wallet_record(address, index, BigInt(amount), bytes);
        return Array.from(wire, (b) => b.toString(16).padStart(2, "0")).join("");
      });
    }, requests);
    process.stdout.write(JSON.stringify(result));
  } finally {
    await browser.close();
  }
}
run().catch((e) => { console.error(e); process.exitCode = 1; });
