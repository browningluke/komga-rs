# Tests of the web interfaces in a browser. Not part of the server image.
FROM python:3.13-slim-trixie@sha256:8ecf205d1da0963036b80808e1d91b2a92c6eb305ecf9e663b5b4934e33d0f1f
# the drivers for graphics cards are a quarter of the size, and not used without a screen
RUN apt-get update \
  && apt-get install -y --no-install-recommends chromium-headless-shell fonts-dejavu-core \
  && dpkg --purge --force-depends libllvm19 libz3-4 mesa-libgallium \
  && rm -rf /var/lib/apt/lists/* \
  && pip install --no-cache-dir --root-user-action=ignore playwright==1.66.1
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 PYTHONPATH=/e2e:/parity
WORKDIR /e2e
