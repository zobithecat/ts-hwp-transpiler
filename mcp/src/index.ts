#!/usr/bin/env node
import { serveStdio } from "@modelcontextprotocol/server/stdio";

import { createServer } from "./server.js";

// Standard output is the protocol's.
console.log = console.error;

serveStdio(() => createServer(), { onerror: (e) => console.error(e) });
