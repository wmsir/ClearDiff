FROM node:22-alpine
WORKDIR /app
COPY --chown=node:node license_server.mjs payment_gateways.mjs ./
RUN mkdir -p /data && chown -R node:node /data
ENV PORT=8790
ENV CLEARDIFF_DATA_DIR=/data
VOLUME ["/data"]
EXPOSE 8790
USER node
CMD ["node", "license_server.mjs"]
