# Control server: Node 24, zero npm dependencies (node:sqlite, node:http).
FROM node:24-alpine
WORKDIR /app
COPY src ./src
COPY panel ./panel
ENV PORT=8300 HOST=0.0.0.0 DATA_DIR=/data NODE_NO_WARNINGS=1
RUN mkdir -p /data && chown node:node /data
EXPOSE 8300
USER node
CMD ["node", "src/server.js"]
