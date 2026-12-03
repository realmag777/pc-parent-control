# Wine + virtual display, to smoke-test the Windows exe without a Windows machine.
FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends wine wine64 xvfb xauth imagemagick fonts-dejavu-core fonts-liberation locales procps curl jq \
 && rm -rf /var/lib/apt/lists/* \
 && sed -i -e 's/# ru_RU.UTF-8/ru_RU.UTF-8/' -e 's/# es_ES.UTF-8/es_ES.UTF-8/' -e 's/# en_US.UTF-8/en_US.UTF-8/' /etc/locale.gen \
 && locale-gen
ENV WINEDEBUG=-all WINEPREFIX=/wine WINEARCH=win64
RUN (Xvfb :98 -screen 0 800x600x24 & export DISPLAY=:98; wineboot --init; wineserver -w) >/dev/null 2>&1 || true
COPY smoke.sh /smoke.sh
ENTRYPOINT ["bash", "/smoke.sh"]
