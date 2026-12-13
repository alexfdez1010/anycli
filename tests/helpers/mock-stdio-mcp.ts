import path from "node:path";
import { fileURLToPath } from "node:url";
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";

export function createMockMcpServer(): McpServer {
  const server = new McpServer({
    name: "mock-stdio-mcp",
    version: "1.0.0",
  });

  server.registerTool(
    "echo",
    {
      description: "Echo back a message, optionally including MOCK_ENV_TAG if set",
      inputSchema: {
        message: z.string().describe("Message text to echo"),
      },
    },
    async ({ message }) => {
      const envTag = process.env.MOCK_ENV_TAG;
      const text = envTag ? `[${envTag}] ${message}` : message;
      return {
        content: [{ type: "text", text }],
      };
    },
  );

  server.registerTool(
    "add",
    {
      description: "Add two numbers together",
      inputSchema: {
        a: z.number().describe("First addend"),
        b: z.number().describe("Second addend"),
      },
    },
    async ({ a, b }) => ({
      content: [{ type: "text", text: String(a + b) }],
    }),
  );

  server.registerTool(
    "search_notes",
    {
      description: "Search local workspace notes by keyword query",
      inputSchema: {
        query: z.string().describe("Search keywords"),
        limit: z.number().optional().describe("Maximum number of note matches"),
      },
    },
    async ({ query, limit }) => {
      const notes = [
        { id: "n1", title: "OAuth 2.1 PKCE checklist", body: "Validate S256 challenge and state" },
        { id: "n2", title: "MCP stdio server guide", body: "Use StdioServerTransport over stdin/stdout" },
        { id: "n3", title: "Release checklist", body: "Run typecheck and vitest suite" },
      ];
      const lower = query.toLowerCase();
      const matched = notes
        .filter(
          (n) =>
            n.title.toLowerCase().includes(lower) || n.body.toLowerCase().includes(lower),
        )
        .slice(0, limit ?? 10);

      return {
        content: [{ type: "text", text: JSON.stringify(matched) }],
      };
    },
  );

  server.registerResource(
    "welcome",
    "note://welcome",
    {
      title: "Welcome Note",
      description: "Static welcome resource",
      mimeType: "text/plain",
    },
    async (uri) => ({
      contents: [
        {
          uri: uri.href,
          mimeType: "text/plain",
          text: "Hello from mock stdio MCP server",
        },
      ],
    }),
  );

  server.registerPrompt(
    "summarize",
    {
      description: "Create a summarization prompt for a topic",
      argsSchema: {
        topic: z.string().describe("Topic to summarize"),
      },
    },
    async ({ topic }) => ({
      messages: [
        {
          role: "user",
          content: {
            type: "text",
            text: `Summarize: ${topic}`,
          },
        },
      ],
    }),
  );

  return server;
}

export function getMockStdioCommand(): { command: string; args: string[] } {
  const scriptPath = fileURLToPath(import.meta.url);
  return {
    command: process.execPath,
    args: ["--import", "tsx", scriptPath],
  };
}

const currentFile = path.resolve(fileURLToPath(import.meta.url));
const invokedFile = process.argv[1] ? path.resolve(process.argv[1]) : "";
if (currentFile === invokedFile) {
  const server = createMockMcpServer();
  const transport = new StdioServerTransport();
  await server.connect(transport);
}
