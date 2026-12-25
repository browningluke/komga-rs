# Tools for comparing servers. Not part of the server image.
FROM python:3.13-slim-trixie@sha256:8ecf205d1da0963036b80808e1d91b2a92c6eb305ecf9e663b5b4934e33d0f1f
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends postgresql-client >/dev/null && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir --root-user-action=ignore \
      pillow==12.0.0 pillow-heif==1.1.1 pillow-jxl-plugin==1.3.6 'psycopg[binary]==3.2.13' pypdfium2==5.1.0 tzdata
ENV PYTHONDONTWRITEBYTECODE=1 PYTHONUNBUFFERED=1 PYTHONPATH=/parity
WORKDIR /parity
