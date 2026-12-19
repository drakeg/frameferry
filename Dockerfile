FROM python:3.13-slim
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg gphoto2 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY pyproject.toml README.md ./
COPY src ./src
COPY tests ./tests
RUN pip install --no-cache-dir -e '.[dev]'
ENTRYPOINT ["frameferry"]
CMD ["doctor"]
