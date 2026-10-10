# REST control server — zero npm dependencies, so this image always builds.
# (The MCP cockpit in src/mcp.js is optional and run separately; it needs
#  `npm install` for @modelcontextprotocol/sdk.)
FROM node:22-alpine

WORKDIR /app
COPY package.json ./
COPY src ./src

ENV PORT=8300
ENV DATA_DIR=/app/data
EXPOSE 8300

CMD ["node", "src/server.js"]
