<?xml version="1.0"?>
<xsl:stylesheet version="1.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html" version="5" encoding="UTF-8" indent="yes" />
  <!-- the description is "<instance> search results for <query>" -->
  <xsl:variable name="query" select="substring-after(/rss/channel/description, ' search results for ')" />
  <xsl:variable name="instance" select="substring-before(/rss/channel/description, ' search results for ')" />
  <xsl:variable name="feed" select="concat(/rss/channel/link, '&amp;format=rss')" />
  <xsl:template match="rss">
    <html xmlns="http://www.w3.org/1999/xhtml" lang="{{ html_lang }}"{% if rtl %} dir="rtl"{% endif %} data-theme="auto">
      <head>
        <title><xsl:value-of select="channel/title" /></title>
        <meta charset="UTF-8" />
        <meta name="viewport" content="width=device-width,initial-scale=1" />
        <meta name="color-scheme" content="light dark" />
        <link rel="stylesheet" href="/static/style.css?v={{ asset_version() }}" type="text/css" />
        <link rel="icon" href="/static/favicon.svg" type="image/svg+xml" />
        <!-- the theme of the switch, else the one of the preferences -->
        <script>
          var theme = document.cookie.match(/(?:^|; )searxng-theme=([^;]*)/) || document.cookie.match(/(?:^|; )simple_style=([^;]*)/);
          if (theme) document.documentElement.setAttribute("data-theme", theme[1]);
        </script>
      </head>
      <body>
        <header class="topbar">
          <div class="topbar__inner frame">
            <a class="brand" href="/">
              <span class="brand__mark" aria-hidden="true">M</span>
              <span class="brand__name"><xsl:value-of select="$instance" /></span>
            </a>
          </div>
        </header>
        <main class="page frame" id="main">
          <div class="page-head">
            <h1>{{ t(s="RSS feed: “{query}”", query='<xsl:value-of select="$query" />') | safe }}</h1>
            <p>{{ t(s="Add this address to a feed reader to follow the search.") }}</p>
          </div>
          <div class="feed-address">
            <span class="copy-field">
              <input type="text" readonly="readonly" aria-label="{{ t(s='Feed address') }}" spellcheck="false">
                <xsl:attribute name="value"><xsl:value-of select="$feed" /></xsl:attribute>
              </input>
              <button class="button" type="button" data-copied="{{ t(s='Copied', cap=true) }}">
                <xsl:attribute name="data-copy"><xsl:value-of select="$feed" /></xsl:attribute>
                {{ t(s="Copy", cap=true) }}
              </button>
            </span>
            <a class="feed-address__open">
              <xsl:attribute name="href"><xsl:value-of select="channel/link" /></xsl:attribute>
              {{ t(s="Open in {instance}", instance='<xsl:value-of select="$instance" />') | safe }}
            </a>
          </div>
          <h2 class="sr-only">{{ t(s="Results") }}</h2>
          <ol class="results">
            <xsl:for-each select="channel/item">
              <xsl:variable name="rest" select="substring-after(link, '://')" />
              <li class="result result--default">
                <div class="result__main">
                  <h3 class="result__title">
                    <a>
                      <xsl:attribute name="href"><xsl:value-of select="link" /></xsl:attribute>
                      <xsl:value-of select="title" />
                    </a>
                  </h3>
                  <div class="result__url">
                    <span class="result__host"><xsl:value-of select="substring-before(concat($rest, '/'), '/')" /></span>
                    <span class="result__path"><xsl:value-of select="substring-before(concat(substring-after($rest, substring-before(concat($rest, '/'), '/')), '?'), '?')" /></span>
                  </div>
                  <div class="result__body">
                    <xsl:if test="normalize-space(pubDate)">
                      <p class="result__meta"><span><xsl:value-of select="pubDate" /></span></p>
                    </xsl:if>
                    <p class="result__snippet"><xsl:value-of select="description" /></p>
                  </div>
                </div>
              </li>
            </xsl:for-each>
          </ol>
        </main>
        <p class="sr-only" role="status" id="copy-status"></p>
        <script>
          document.addEventListener("click", function (event) {
            var button = event.target.closest("[data-copy]");
            if (!button || !navigator.clipboard) return;
            navigator.clipboard.writeText(button.getAttribute("data-copy")).then(function () {
              var label = button.textContent;
              var copied = button.getAttribute("data-copied");
              if (label === copied) return;
              document.getElementById("copy-status").textContent = copied;
              button.textContent = copied;
              setTimeout(function () { button.textContent = label; }, 1200);
            });
          });
        </script>
      </body>
    </html>
  </xsl:template>
</xsl:stylesheet>
