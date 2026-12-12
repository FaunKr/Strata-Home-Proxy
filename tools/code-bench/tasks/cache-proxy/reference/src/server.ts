// The caching reverse proxy's entry point.

import { Cache } from "./cache";
import { Origin, handle } from "./proxy";

const http: any = require("http");

interface Options {
  port: number;
  origin: Origin;
}

function parse(argv: string[]): Options | null {
  let port: number | null = null;
  let originText: string | null = null;
  for (let index = 0; index < argv.length; index += 1) {
    const option = argv[index];
    if (option === "--port" && index + 1 < argv.length) {
      port = Number(argv[index + 1]);
      index += 1;
    } else if (option === "--origin" && index + 1 < argv.length) {
      originText = argv[index + 1];
      index += 1;
    } else {
      return null;
    }
  }
  if (port === null || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  if (originText === null) return null;
  const found = /^http:\/\/([^/:]+)(?::([0-9]+))?\/?$/.exec(originText);
  if (!found) return null;
  const originPort = found[2] === undefined ? 80 : Number(found[2]);
  if (!Number.isInteger(originPort) || originPort < 1 || originPort > 65535) return null;
  return { port, origin: { hostname: found[1], port: originPort } };
}

function fail(message: string): void {
  process.stderr.write(`cache-proxy: ${message}\n`);
  process.exitCode = 2;
}

function main(): void {
  const options = parse(process.argv.slice(2));
  if (options === null) {
    fail("usage: node dist/server.js --port PORT --origin http://HOST[:PORT]");
    return;
  }
  const cache = new Cache();
  const inFlight = new Map();
  const server: Server = http.createServer((request: IncomingMessage, response: ServerResponse) => {
    handle(request, response, options.origin, cache, inFlight).catch((error: Error) => {
      const body = Buffer.from(JSON.stringify({ error: String(error.message ?? error) }), "utf8");
      response.writeHead(502, {
        "content-type": "application/json",
        "content-length": String(body.length),
        "x-cache": "MISS",
      });
      response.end(body);
    });
  });
  server.listen(options.port, "127.0.0.1", () => {});
}

main();
