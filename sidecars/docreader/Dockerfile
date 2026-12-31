FROM python:3.12-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
      poppler-utils \
      tesseract-ocr \
      libreoffice-writer-nogui \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 docreader

WORKDIR /app
COPY server.py /app/server.py

USER 10001
ENV DOCREADER_HOST=0.0.0.0
ENV DOCREADER_PORT=18998
EXPOSE 18998

CMD ["python3", "/app/server.py"]
