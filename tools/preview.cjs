// Local-only product preview. Serves the real UI with a separate, in-memory
// Tauri substitute; never reads history, installs hooks, or invokes the app.
const http = require("node:http");
const fs = require("node:fs");
const path = require("node:path");

const uiRoot = path.resolve(__dirname, "../ui");
const previewRoot = path.join(__dirname, "preview");
const port = Number(process.env.BREATHER_PREVIEW_PORT || 18743);
if (!Number.isInteger(port) || port < 1024 || port > 65535) {
  throw new Error("BREATHER_PREVIEW_PORT must be between 1024 and 65535");
}
const contentTypes = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".png": "image/png",
  ".woff2": "font/woff2",
};

const server = http.createServer((request, response) => {
  if (request.method !== "GET" && request.method !== "HEAD") {
    response.writeHead(405).end();
    return;
  }
  const url = new URL(request.url, `http://127.0.0.1:${port}`);
  let root;
  let relative;
  if (url.pathname === "/") {
    root = previewRoot;
    relative = "index.html";
  } else if (url.pathname.startsWith("/app/")) {
    root = uiRoot;
    relative = url.pathname.slice(5);
  } else if (url.pathname === "/mock.js") {
    root = previewRoot;
    relative = "mock.js";
  } else {
    response.writeHead(404).end();
    return;
  }
  const file = path.resolve(root, relative);
  if (!file.startsWith(root + path.sep)) {
    response.writeHead(404).end();
    return;
  }
  try {
    const realFile = fs.realpathSync(file);
    if (!realFile.startsWith(root + path.sep)) throw new Error("outside preview");
    let content = fs.readFileSync(realFile);
    if (root === uiRoot && relative === "index.html") {
      content = content.toString().replace("<head>", '<head><script src="/mock.js"></script>');
    }
    response.writeHead(200, {
      "Content-Type": contentTypes[path.extname(realFile)] || "application/octet-stream",
      "Cache-Control": "no-store",
      "X-Content-Type-Options": "nosniff",
    });
    response.end(request.method === "HEAD" ? undefined : content);
  } catch {
    response.writeHead(404).end();
  }
});
server.on("error", (error) => {
  console.error(`Preview could not start: ${error.code || "unknown error"}`);
  process.exitCode = 1;
});
server.listen(port, "127.0.0.1", () => {
  console.log(`Breather preview: http://127.0.0.1:${port}`);
  console.log("Simulated data only. Press Ctrl+C to stop.");
});
