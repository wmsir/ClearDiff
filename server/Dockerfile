FROM node:22-alpine
WORKDIR /app
COPY license_server.mjs ./
ENV PORT=8790
ENV CLEARDIFF_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8790
CMD ["node", "license_server.mjs"]
