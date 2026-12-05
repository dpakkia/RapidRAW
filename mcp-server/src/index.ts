#!/usr/bin/env node
// stdio entry point of the RapidRAW Agent MCP server.
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';

import { createServer } from './server.js';

const server = createServer();
await server.connect(new StdioServerTransport());
// stdout belongs to the protocol: log only to stderr.
console.error('rapidraw-agent MCP server ready (stdio)');
