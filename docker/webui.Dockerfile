# Builds both web interfaces. The context is the webui directory:
#   docker build -f docker/webui.Dockerfile webui
# The result is an image with only /public, laid out like the Gradle tasks webuiCopyDist, webuiCopyIndex,
# nextuiCopyDist, and nextuiCopyIndex of komga/build.gradle.kts, without their Thymeleaf attributes.
#
# index.html and index-next.html are templates. For a base path like "" or "/komga", the server must:
# 1. In every attribute matching ((?:src|content|href)=")([\w]*/.*?)("), add a leading slash to the second group
#    if it has none, then put the base path before it. Attributes starting with a dot or a scheme don't match.
# 2. Remove the attribute th:inline="javascript", with the space before it.
# 3. Replace /*[(${"'" + baseUrl + "'"})]*/ '/' with the base path followed by a slash, in single quotes.
# `./dev parity webui` compares all files with the ones of Komga. The only difference is an id which webpack makes from the
# absolute path of the sources, and what follows from it: hashes in the names of some files, and names of minified variables.

# Versions are in the .nvmrc files. The result does not depend on the platform.
FROM --platform=$BUILDPLATFORM node:22-trixie AS webui
WORKDIR /src
# a dependency is on GitHub, its lock entry uses ssh
RUN git config --global url.https://github.com/.insteadOf ssh://git@github.com/
COPY komga-webui/package.json komga-webui/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY komga-webui/ ./
# Type checking needs more than 4 GB and does not change the output: these are unmodified copies, checked upstream.
RUN echo "const c = require('./vue.config.js'); module.exports = { ...c, chainWebpack: x => x.plugins.delete('fork-ts-checker') }" > vue.build.js
RUN VUE_CLI_SERVICE_CONFIG_PATH=$PWD/vue.build.js npm run build

FROM --platform=$BUILDPLATFORM node:24-trixie AS nextui
WORKDIR /src
COPY next-ui/package.json next-ui/package-lock.json ./
RUN PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm ci --no-audit --no-fund
COPY next-ui/ ./
RUN npm run build:with-i18n

FROM --platform=$BUILDPLATFORM node:22-trixie AS public
COPY --from=webui /src/dist /public
COPY --from=nextui /src/dist /next
RUN mv /next/index.html /next/index-next.html && cp -r /next/. /public/

FROM scratch
COPY --from=public /public /public
