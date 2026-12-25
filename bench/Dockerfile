# The tools of the parity tool, and a load generator which needs less CPU than the servers. Not part of the server image.
FROM komga-rs-parity
RUN apt-get update && apt-get install -y --no-install-recommends wrk && rm -rf /var/lib/apt/lists/*
