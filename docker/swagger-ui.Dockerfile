# The files of Swagger UI, with the version of the original server (swagger-ui in the springdoc dependencies).
# The result is an image with only /public/swagger-ui, to copy next to the web interfaces in KOMGA_WEBUI_DIR.
FROM --platform=$BUILDPLATFORM node:22-trixie AS swagger-ui
ARG SWAGGER_UI_VERSION=5.21.0
WORKDIR /src
RUN npm pack --silent "swagger-ui-dist@$SWAGGER_UI_VERSION" && tar -xzf *.tgz && mkdir -p /public/swagger-ui \
    && cd package && cp LICENSE NOTICE index.html index.css oauth2-redirect.html favicon-*.png \
      swagger-ui.css swagger-ui-bundle.js swagger-ui-standalone-preset.js /public/swagger-ui/

FROM scratch
COPY --from=swagger-ui /public /public
