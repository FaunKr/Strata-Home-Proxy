// Node's own types are not installed in this offline image, so the few
// pieces of Node this project uses are declared here.
declare function require(name: string): any;

declare const process: {
  argv: string[];
  stderr: { write(text: string): void };
  exitCode: number | undefined;
};

interface ByteBody {
  readonly length: number;
  toString(encoding?: string): string;
}

declare const Buffer: {
  from(text: string, encoding?: string): ByteBody;
  concat(chunks: ByteBody[]): ByteBody;
};

interface IncomingMessage {
  method?: string;
  url?: string;
  statusCode?: number;
  headers: Record<string, string | string[] | undefined>;
  on(event: "data", listener: (chunk: ByteBody) => void): void;
  on(event: "end", listener: () => void): void;
  on(event: "error", listener: (error: Error) => void): void;
}

interface ServerResponse {
  statusCode: number;
  setHeader(name: string, value: string | number): void;
  writeHead(status: number, headers?: Record<string, string | number>): void;
  end(body?: ByteBody | string): void;
}

interface Server {
  listen(port: number, host: string, callback: () => void): void;
}

interface ClientRequest {
  on(event: "error", listener: (error: Error) => void): void;
  setTimeout(milliseconds: number, listener: () => void): void;
  destroy(error?: Error): void;
  end(body?: ByteBody): void;
}
