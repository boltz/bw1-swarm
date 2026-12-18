FROM python:3.12-slim
RUN apt-get update \
    && apt-get install -y --no-install-recommends clang \
    && rm -rf /var/lib/apt/lists/* \
    && pip install --no-cache-dir ninja==1.11.1.1
