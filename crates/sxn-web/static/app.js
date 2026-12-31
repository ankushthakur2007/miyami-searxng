/* ---------------------------------------------------------------------------
   searxng-rs — interface behaviour
   - theme toggle (light / dark / auto, stored in a cookie)
   - search suggestions with a keyboard navigable listbox
   - the home feed (the RSS feeds the user added, stored in the browser)
   --------------------------------------------------------------------------- */

(function () {
  "use strict";

  // the texts in the language of the page (the data-t-* attributes of this
  // script, base.html); `fallback` is the English one
  var script = document.currentScript;
  function tr(key, fallback) {
    return (script && script.getAttribute("data-t-" + key)) || fallback;
  }

  /* ------------------------------------------------------------- theme -- */

  function readCookie(name) {
    var match = document.cookie.match(new RegExp("(?:^|; )" + name + "=([^;]*)"));
    return match ? decodeURIComponent(match[1]) : null;
  }

  function writeCookie(name, value) {
    document.cookie =
      name + "=" + encodeURIComponent(value) + "; path=/; max-age=31536000; samesite=lax";
  }

  var themeSelect = document.querySelector("[data-theme-toggle]");

  function applyTheme(theme) {
    document.documentElement.setAttribute("data-theme", theme);
    if (themeSelect) {
      // the name tells the state, not only the action
      var label = tr("theme", "Theme") + ": " + tr(theme, theme);
      themeSelect.setAttribute("title", label);
      themeSelect.setAttribute("aria-label", label + ". " + tr("switch-theme", "Switch theme"));
    }
  }

  var reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

  // one polite status for the screen readers ("Copied", "Page 2 loaded")
  var liveStatus = document.createElement("p");
  liveStatus.className = "sr-only";
  liveStatus.setAttribute("role", "status");
  document.body.appendChild(liveStatus);
  function announce(text) {
    liveStatus.textContent = "";
    window.setTimeout(function () {
      liveStatus.textContent = text;
    }, 50);
  }

  /* ---------------------------------------------------------- phone menu -- */

  // the <details> of the header: a click outside, Esc or the focus leaving
  // the header closes it (the panel would cover the next focused control)
  var menu = document.querySelector("[data-menu]");
  if (menu) {
    menu.parentNode.addEventListener("focusout", function (event) {
      if (menu.open && !event.currentTarget.contains(event.relatedTarget)) menu.open = false;
    });
    document.addEventListener("click", function (event) {
      if (menu.open && !event.target.closest(".topbar")) menu.open = false;
    });
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && menu.open) {
        menu.open = false;
        menu.querySelector("summary").focus();
      }
    });
  }

  // the engines list of a result is a small popover: a click elsewhere or
  // Esc closes it
  document.addEventListener("click", function (event) {
    Array.prototype.forEach.call(document.querySelectorAll("details.engines[open]"), function (open) {
      if (!open.contains(event.target)) open.open = false;
    });
  });
  document.addEventListener("keydown", function (event) {
    var open = event.key === "Escape" && document.querySelector("details.engines[open]");
    if (!open) return;
    open.open = false;
    open.querySelector("summary").focus();
  });

  /* ---------------------------------------------------------------- tabs -- */

  // a row of tabs that scrolls: fade the side that has more tabs, and show
  // the current tab
  // `scrollLeft` is negative from right to left: the distance from the
  // start is its size, a move by the boxes works in both directions
  function scrollBy(row, link, offset) {
    var box = row.getBoundingClientRect();
    var item = link.getBoundingClientRect();
    row.scrollLeft += item.left - box.left - offset(box, item);
  }
  Array.prototype.forEach.call(document.querySelectorAll("[data-tabs]"), function (row) {
    function update() {
      var scrolled = Math.abs(row.scrollLeft);
      row.toggleAttribute("data-overflow-start", scrolled > 1);
      row.toggleAttribute("data-overflow-end", scrolled + row.clientWidth < row.scrollWidth - 1);
    }
    // the current tab, or the selected segment of a filter (a phone scrolls
    // long labels)
    var current = row.querySelector('[aria-current="page"], [aria-current="true"]');
    if (current && row.scrollWidth > row.clientWidth) {
      scrollBy(row, current, function (box, item) {
        return (box.width - item.width) / 2;
      });
    }
    // a tab focused at the faded edge is moved to the middle (keyboard)
    row.addEventListener("focusin", function (event) {
      var box = row.getBoundingClientRect();
      var item = event.target.getBoundingClientRect();
      if (item.left < box.left + 24 || item.right > box.right - 24) {
        scrollBy(row, event.target, function (box_, item_) {
          return (box_.width - item_.width) / 2;
        });
      }
    });
    row.addEventListener("scroll", update, { passive: true });
    window.addEventListener("resize", update);
    update();
  });

  // the section links of a long page (preferences): the section in view is
  // the current one; without JS they are plain anchors
  var sectionNav = document.querySelector("[data-section-nav]");
  if (sectionNav && "IntersectionObserver" in window) {
    var sectionLinks = sectionNav.querySelectorAll('a[href^="#"]');
    var sectionObserver = new IntersectionObserver(
      function (entries) {
        entries.forEach(function (entry) {
          if (!entry.isIntersecting) return;
          Array.prototype.forEach.call(sectionLinks, function (link) {
            var current = link.getAttribute("href") === "#" + entry.target.id;
            if (!current) return link.removeAttribute("aria-current");
            link.setAttribute("aria-current", "true");
            // keep it in the visible part of the row (a jump, no animation)
            var box = sectionNav.getBoundingClientRect();
            var item = link.getBoundingClientRect();
            if (item.left < box.left || item.right > box.right) {
              scrollBy(sectionNav, link, function () {
                return 16;
              });
            }
          });
        });
      },
      // a band under the header and the sections row
      { rootMargin: "-120px 0px -60% 0px" }
    );
    Array.prototype.forEach.call(sectionLinks, function (link) {
      var target = document.getElementById(link.getAttribute("href").slice(1));
      if (target) sectionObserver.observe(target);
    });
  }

  if (themeSelect) {
    applyTheme(document.documentElement.getAttribute("data-theme") || "auto");
    themeSelect.addEventListener("click", function () {
      var order = ["auto", "light", "dark"];
      var current = document.documentElement.getAttribute("data-theme") || "auto";
      var next = order[(order.indexOf(current) + 1) % order.length];
      applyTheme(next);
      writeCookie("searxng-theme", next);
    });
  }

  /* --------------------------------------- search on category select -- */

  // the preference "search_on_category_select": a category of the start
  // page searches the typed query at once
  if (document.body.hasAttribute("data-search-on-category-select")) {
    document.addEventListener("click", function (event) {
      var tab = event.target.closest(".landing .tab");
      var typed = document.querySelector("[data-search-input]");
      if (!tab || !typed || !typed.value.trim()) return;
      event.preventDefault();
      var target = new URL(tab.href);
      target.searchParams.set("q", typed.value);
      window.location.href = target.toString();
    });
  }

  /* -------------------------------------------------------- suggestions -- */

  var form = document.querySelector("[data-search-form]");
  var input = document.querySelector("[data-search-input]");
  var list = document.querySelector("[data-suggestions]");
  var clear = document.querySelector("[data-search-clear]");

  if (form && input) {
    var provider = form.getAttribute("data-provider") || "";
    var minimum = parseInt(form.getAttribute("data-autocomplete-min") || "4", 10);
    var timer = null;
    var controller = null;
    var active = -1;
    var items = [];

    var ICON =
      '<svg viewBox="0 0 24 24" fill="none" aria-hidden="true"><circle cx="10.5" cy="10.5" r="7" stroke="currentColor" stroke-width="2"/><path d="m16 16 5 5" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>';

    function renderSuggestions(list_) {
      if (!list) return;
      items = list_ || [];
      list.innerHTML = "";
      input.removeAttribute("aria-activedescendant");
      if (!items.length) {
        list.hidden = true;
        list.removeAttribute("data-open");
        input.setAttribute("aria-expanded", "false");
        return;
      }
      var typed = input.value.replace(/^\s+/, "");
      items.forEach(function (suggestion, index) {
        var li = document.createElement("li");
        li.setAttribute("role", "option");
        li.id = "suggestion-" + index;
        li.innerHTML = ICON;
        // the text comes from a backend: built as nodes, never as HTML
        var text = document.createElement("span");
        text.className = "suggestions__text";
        text.dir = "auto";
        if (typed && suggestion.toLowerCase().indexOf(typed.toLowerCase()) === 0 && suggestion.length > typed.length) {
          var head = document.createElement("span");
          head.className = "suggestions__typed";
          head.textContent = suggestion.slice(0, typed.length);
          var tail = document.createElement("b");
          tail.textContent = suggestion.slice(typed.length);
          text.appendChild(head);
          text.appendChild(tail);
        } else {
          text.textContent = suggestion;
        }
        li.appendChild(text);
        li.addEventListener("mousedown", function (event) {
          event.preventDefault();
          input.value = suggestion;
          form.submit();
        });
        list.appendChild(li);
      });
      list.hidden = false;
      list.setAttribute("data-open", "true");
      input.setAttribute("aria-expanded", "true");
      active = -1;
    }

    function highlight(index) {
      if (!list) return;
      Array.prototype.forEach.call(list.children, function (child, position) {
        if (position === index) {
          child.setAttribute("aria-selected", "true");
          input.setAttribute("aria-activedescendant", child.id);
        } else {
          child.removeAttribute("aria-selected");
        }
      });
      active = index;
    }

    function fetchSuggestions() {
      // untrimmed like upstream: a trailing space ends a bang, the server
      // then completes nothing
      var value = input.value;
      // a bang, language or timeout being typed is completed by the server
      // itself, without a backend and before the minimum length
      var special = /(^|\s)[!:<]\S*$/.test(value);
      if (!special && (!provider || value.length < minimum)) {
        renderSuggestions([]);
        return;
      }
      if (controller) controller.abort();
      controller = new AbortController();
      fetch("/autocompleter?q=" + encodeURIComponent(value), {
        signal: controller.signal,
        // asks for the plain list (without it: the OpenSearch form)
        headers: { "X-Requested-With": "XMLHttpRequest" },
      })
        .then(function (response) {
          return response.ok ? response.json() : [];
        })
        .then(function (data) {
          // the OpenSearch form is [query, [suggestions], ...]
          if (Array.isArray(data) && Array.isArray(data[1])) data = data[1];
          renderSuggestions(Array.isArray(data) ? data.slice(0, 8) : []);
        })
        .catch(function () {
          /* aborted or offline — keep the current state */
        });
    }

    input.addEventListener("input", function () {
      form.classList.toggle("has-value", input.value.length > 0);
      window.clearTimeout(timer);
      timer = window.setTimeout(fetchSuggestions, 140);
    });

    input.addEventListener("keydown", function (event) {
      if (!list || list.hidden) return;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        highlight((active + 1) % items.length);
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        highlight((active - 1 + items.length) % items.length);
      } else if (event.key === "Enter" && active >= 0) {
        event.preventDefault();
        input.value = items[active];
        renderSuggestions([]);
        form.submit();
      } else if (event.key === "Escape") {
        renderSuggestions([]);
      }
    });

    document.addEventListener("click", function (event) {
      if (list && !form.contains(event.target)) renderSuggestions([]);
    });
    // the open list would cover the next focused control (an option keeps
    // the focus in the input: its mousedown is prevented)
    form.addEventListener("focusout", function (event) {
      if (list && !form.contains(event.relatedTarget)) renderSuggestions([]);
    });

    if (clear) {
      clear.addEventListener("click", function () {
        input.value = "";
        input.focus();
        form.classList.remove("has-value");
        renderSuggestions([]);
      });
    }

    form.classList.toggle("has-value", input.value.length > 0);

    // show a small indicator while the engines are working
    form.addEventListener("submit", function () {
      document.body.classList.add("is-loading");
    });
  }

  /* ------------------------------------------------------- copy button -- */

  document.addEventListener("click", function (event) {
    var button = event.target.closest("[data-copy]");
    if (!button) return;
    event.preventDefault();
    var value = button.getAttribute("data-copy");
    // the shared status says it; an icon button shows it with its colour, a
    // text button with its text
    var done = function () {
      announce(tr("copied", "Copied"));
      var text = button.children.length ? null : button.textContent;
      if (text) button.textContent = tr("copied", "Copied");
      button.setAttribute("data-copied", "");
      window.setTimeout(function () {
        if (text) button.textContent = text;
        button.removeAttribute("data-copied");
      }, 1200);
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(value).then(done, function () {});
    } else {
      var field = document.createElement("textarea");
      field.value = value;
      document.body.appendChild(field);
      field.select();
      try {
        document.execCommand("copy");
        done();
      } catch (error) {
        /* ignore */
      }
      document.body.removeChild(field);
    }
  });

  /* -------------------------------------------------------- back to top -- */

  var toTop = document.createElement("button");
  toTop.className = "to-top";
  toTop.type = "button";
  toTop.textContent = "↑";
  toTop.setAttribute("aria-label", tr("back-to-top", "Back to top"));
  toTop.addEventListener("click", function () {
    window.scrollTo({ top: 0, behavior: reduceMotion.matches ? "auto" : "smooth" });
  });
  document.body.appendChild(toTop);

  function updateToTop() {
    toTop.classList.toggle("is-visible", window.scrollY > 600);
  }
  window.addEventListener("scroll", updateToTop, { passive: true });
  updateToTop();

  /* ------------------------------------------------------------ gallery -- */

  // an image that cannot be loaded is removed instead of showing a broken
  // icon; a gallery tile then shows the title on a neutral background
  function dropImage(image) {
    var frame = image.closest(".gallery__frame");
    if (frame) frame.classList.add("gallery__frame--broken");
    image.remove();
  }
  // a static list: removing from the live document.images skips the next one
  Array.prototype.forEach.call(document.querySelectorAll("img"), function (image) {
    if (image.complete && image.naturalWidth === 0) {
      dropImage(image);
      return;
    }
    image.addEventListener("error", function () {
      dropImage(image);
    });
    // a loaded thumbnail gets its light plate (a dark logo on a transparent
    // background), never the empty or the loading box
    if (image.complete) image.classList.add("is-loaded");
    else image.addEventListener("load", function () { image.classList.add("is-loaded"); });
  });

  // the details of an image (upstream's detail view): a modal <dialog> with
  // the image, its source and its metadata; ←/→ step through the gallery
  var galleryItems = Array.prototype.slice.call(document.querySelectorAll("[data-lightbox]"));
  var icon = function (path) {
    return '<svg viewBox="0 0 24 24" width="20" height="20" fill="none" aria-hidden="true"><path d="' + path +
      '" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  };
  var viewer = null;
  var viewerIndex = 0;
  var viewerOpener = null;

  function buildViewer() {
    viewer = document.createElement("dialog");
    viewer.className = "viewer";
    viewer.setAttribute("aria-labelledby", "viewer-title");
    viewer.innerHTML =
      '<div class="viewer__bar">' +
      '<button class="viewer__prev" type="button" aria-label="Previous image">' + icon("m14.5 6-6 6 6 6") + "</button>" +
      '<button class="viewer__next" type="button" aria-label="Next image">' + icon("m9.5 6 6 6-6 6") + "</button>" +
      '<button class="viewer__close" type="button" aria-label="Close" autofocus>' + icon("m6 6 12 12M18 6 6 18") + "</button>" +
      "</div>" +
      '<div class="viewer__media"><img alt=""></div>' +
      '<div class="viewer__body">' +
      '<p class="viewer__note" hidden>The original could not be loaded</p>' +
      '<h2 class="viewer__title" id="viewer-title"></h2>' +
      '<p class="viewer__source"><span class="viewer__host"></span>' +
      '<a class="button viewer__visit" target="_blank" rel="noopener noreferrer">Visit page</a></p>' +
      '<a class="viewer__open" target="_blank" rel="noopener noreferrer">Open image</a>' +
      '<dl class="viewer__details"></dl>' +
      "</div>";
    document.body.appendChild(viewer);
    [
      [".viewer__prev", "aria-label", "previous-image", "Previous image"],
      [".viewer__next", "aria-label", "next-image", "Next image"],
      [".viewer__close", "aria-label", "close", "Close"],
      [".viewer__note", "textContent", "original-failed", "The original could not be loaded"],
      [".viewer__visit", "textContent", "visit-page", "Visit page"],
      [".viewer__open", "textContent", "open-image", "Open image"]
    ].forEach(function (text) {
      var node = viewer.querySelector(text[0]);
      if (text[1] === "textContent") node.textContent = tr(text[2], text[3]);
      else node.setAttribute(text[1], tr(text[2], text[3]));
    });
    viewer.querySelector(".viewer__prev").addEventListener("click", function () {
      showImage(viewerIndex - 1);
    });
    viewer.querySelector(".viewer__next").addEventListener("click", function () {
      showImage(viewerIndex + 1);
    });
    viewer.querySelector(".viewer__close").addEventListener("click", function () {
      viewer.close();
    });
    // a click on the backdrop (the dialog itself, outside its content) closes it
    viewer.addEventListener("click", function (event) {
      if (event.target === viewer) viewer.close();
    });
    viewer.addEventListener("keydown", function (event) {
      // the next image is to the right, from right to left to the left
      var forward = document.documentElement.dir === "rtl" ? "ArrowLeft" : "ArrowRight";
      var back = forward === "ArrowLeft" ? "ArrowRight" : "ArrowLeft";
      if (event.key === forward) showImage(viewerIndex + 1);
      else if (event.key === back) showImage(viewerIndex - 1);

    });
    viewer.addEventListener("close", function () {
      document.body.style.overflow = "";
      if (viewerOpener) viewerOpener.focus();
    });
  }

  function showImage(index) {
    viewerIndex = (index + galleryItems.length) % galleryItems.length;
    var frame = galleryItems[viewerIndex];
    var image = viewer.querySelector(".viewer__media img");
    var note = viewer.querySelector(".viewer__note");
    var thumbnail = frame.querySelector("img");
    var original = frame.getAttribute("data-lightbox");
    // the loaded thumbnail at once, the original when it has arrived
    image.hidden = false;
    image.src = thumbnail ? thumbnail.currentSrc || thumbnail.src : original;
    note.hidden = true;
    if (original && original !== image.src) {
      var full = new Image();
      full.referrerPolicy = "no-referrer";
      full.onload = function () {
        if (galleryItems[viewerIndex] === frame) image.src = original;
      };
      full.onerror = function () {
        if (galleryItems[viewerIndex] !== frame) return;
        note.hidden = false;
        // no thumbnail either: an empty panel, not a broken image
        if (!thumbnail) image.hidden = true;
      };
      full.src = original;
    }
    image.alt = frame.getAttribute("data-caption") || "";
    viewer.querySelector(".viewer__title").textContent = image.alt;
    viewer.querySelector(".viewer__host").textContent = frame.getAttribute("data-host") || "";
    viewer.querySelector(".viewer__visit").href = frame.href;
    var open = viewer.querySelector(".viewer__open");
    open.hidden = !original;
    if (original) open.href = original;
    var details = viewer.querySelector(".viewer__details");
    details.replaceChildren();
    var fields = (frame.getAttribute("data-details") || "").split("|");
    for (var i = 0; i + 1 < fields.length; i += 2) {
      var term = document.createElement("dt");
      term.textContent = fields[i];
      var value = document.createElement("dd");
      value.textContent = fields[i + 1];
      details.append(term, value);
    }
  }

  document.addEventListener("click", function (event) {
    var frame = event.target.closest("[data-lightbox]");
    if (!frame || !("HTMLDialogElement" in window)) return;
    event.preventDefault();
    if (!viewer) buildViewer();
    viewerOpener = frame;
    showImage(galleryItems.indexOf(frame));
    viewer.showModal();
    document.body.style.overflow = "hidden";
  });

  // the tiles of the gallery get the aspect ratio of the loaded image when
  // the metadata did not give it (works for every image engine)
  Array.prototype.forEach.call(
    document.querySelectorAll(".gallery__frame img"),
    function (image) {
      var apply = function () {
        if (!image.naturalWidth || !image.naturalHeight) return;
        var ratio = Math.min(2.5, Math.max(0.5, image.naturalWidth / image.naturalHeight));
        var item = image.closest(".gallery__item");
        if (item) item.style.setProperty("--aspect", ratio.toFixed(3));
      };
      if (image.complete && image.naturalWidth) {
        apply();
      } else {
        image.addEventListener("load", apply);
      }
    }
  );

  /* ------------------------------------------------------------- videos -- */

  // the video (or the player of a result) is only loaded when the user
  // clicks on it
  document.addEventListener("click", function (event) {
    var preview = event.target.closest(".video__preview[data-embed], .result__media [data-embed]");
    if (!preview) return;
    var embed = preview.getAttribute("data-embed");
    if (!embed) return;
    var iframe = document.createElement("iframe");
    var source =
      embed.indexOf("autoplay") === -1
        ? embed + (embed.indexOf("?") === -1 ? "?autoplay=1" : "&autoplay=1")
        : embed;
    iframe.src = source;
    iframe.title = preview.getAttribute("data-title") || "video";
    iframe.allow = "accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture";
    iframe.allowFullscreen = true;
    iframe.setAttribute("referrerpolicy", "no-referrer");
    // the player takes the place of its button (an iframe is no content of
    // a button) and the focus, which would otherwise fall to the page
    if (preview.closest(".result__media")) {
      preview.replaceWith(iframe);
    } else {
      var frame = document.createElement("div");
      frame.className = "video__preview video__preview--playing";
      frame.appendChild(iframe);
      preview.replaceWith(frame);
    }
    iframe.focus();
  });

  /* --------------------------------------------------------------- maps -- */

  // the map of a place: nothing is loaded from openstreetmap.org before the
  // user asks for it
  document.addEventListener("click", function (event) {
    var button = event.target.closest("[data-map-lat]");
    if (!button) return;
    var box = button.closest(".result") && button.closest(".result").querySelector(".result__map");
    if (!box) return;
    if (!box.hidden) {
      box.hidden = true;
      button.setAttribute("aria-expanded", "false");
      (button.querySelector("span") || button).textContent = tr("show-map", "Show map");
      return;
    }
    if (!box.firstChild) {
      var lat = parseFloat(button.getAttribute("data-map-lat"));
      var lon = parseFloat(button.getAttribute("data-map-lon"));
      // Nominatim's order: min lat, max lat, min lon, max lon
      var bbox = (button.getAttribute("data-map-bbox") || "").split(",").map(parseFloat);
      if (bbox.length !== 4 || bbox.some(isNaN)) {
        bbox = [lat - 0.005, lat + 0.005, lon - 0.008, lon + 0.008];
      }
      var iframe = document.createElement("iframe");
      iframe.src =
        "https://www.openstreetmap.org/export/embed.html?layer=mapnik&bbox=" +
        [bbox[2], bbox[0], bbox[3], bbox[1]].join(",") +
        (isNaN(lat) || isNaN(lon) ? "" : "&marker=" + lat + "," + lon);
      iframe.title = "map";
      iframe.loading = "lazy";
      iframe.setAttribute("referrerpolicy", "no-referrer");
      iframe.setAttribute("sandbox", "allow-scripts allow-same-origin");
      box.appendChild(iframe);
    }
    box.hidden = false;
    button.setAttribute("aria-expanded", "true");
    (button.querySelector("span") || button).textContent = tr("hide-map", "Hide map");
  });

  /* --------------------------------------------------------- the service worker -- */

  // the app can be installed and starts without a network
  // base.html gives the url with the version (the static files are cached)
  var serviceWorkerUrl =
    (document.currentScript && document.currentScript.getAttribute("data-sw")) || "/static/sw.js";
  if ("serviceWorker" in navigator && location.protocol !== "file:") {
    window.addEventListener("load", function () {
      navigator.serviceWorker.register(serviceWorkerUrl).catch(function () {
        // no service worker: the app still works
      });
    });
  }

  /* ------------------------------------------------------ the search history -- */

  // the last searches of this browser (nothing leaves the device)
  var HISTORY_KEY = "miyami.history";
  var HISTORY_MAX = 12;

  function readHistory() {
    try {
      var stored = window.localStorage.getItem(HISTORY_KEY);
      var list = stored ? JSON.parse(stored) : [];
      return Array.isArray(list) ? list : [];
    } catch (error) {
      return [];
    }
  }

  function writeHistory(list) {
    try {
      window.localStorage.setItem(HISTORY_KEY, JSON.stringify(list.slice(0, HISTORY_MAX)));
    } catch (error) {
      // the storage is full or blocked: the history is a nice to have
    }
  }

  // the query of the current page is the newest one
  var historyQuery = input && input.value ? input.value.trim() : "";
  if (historyQuery && historyQuery.length > 1 && !/^\s*[!:<]/.test(historyQuery)) {
    var history = readHistory().filter(function (item) {
      return item !== historyQuery;
    });
    history.unshift(historyQuery);
    writeHistory(history);
  }

  // the start page shows the recent searches
  var historyBox = document.getElementById("history");
  var historySection = document.getElementById("history-section");
  if (historyBox && historySection) {
    var recent = readHistory();
    if (recent.length) {
      recent.forEach(function (item) {
        var link = document.createElement("a");
        link.href = "/search?q=" + encodeURIComponent(item);
        link.textContent = item;
        link.dir = "auto";
        historyBox.appendChild(link);
      });
      historySection.hidden = false;
    }
  }

  /* -------------------------------------------------------- the home feed -- */

  // the feeds the user added (they never leave the browser)
  var FEED_KEY = "miyami.feeds";
  var FEED_MAX_ITEMS = 30;

  function readFeeds() {
    try {
      var stored = window.localStorage.getItem(FEED_KEY);
      var list = stored ? JSON.parse(stored) : [];
      return Array.isArray(list)
        ? list.filter(function (item) {
            return typeof item === "string" && /^https?:\/\//i.test(item);
          })
        : [];
    } catch (error) {
      return [];
    }
  }

  function writeFeeds(list) {
    try {
      window.localStorage.setItem(FEED_KEY, JSON.stringify(list));
    } catch (error) {
      // the storage is full or blocked: the feed is a nice to have
    }
  }

  function feedHost(url) {
    try {
      return new URL(url).hostname.replace(/^www\./, "");
    } catch (error) {
      return url;
    }
  }

  var feedForm = document.getElementById("feed-form");
  var feedInput = document.getElementById("feed-url");
  var feedList = document.getElementById("feeds");
  var feedBox = document.getElementById("feed");
  var feedEmpty = document.getElementById("feed-empty");

  function renderFeedList() {
    if (!feedList) return;
    var feeds = readFeeds();
    feedList.textContent = "";
    feeds.forEach(function (url) {
      var chip = document.createElement("span");
      chip.className = "feed-chip";

      var link = document.createElement("a");
      link.href = url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      link.textContent = feedHost(url);

      var remove = document.createElement("button");
      remove.type = "button";
      remove.className = "feed-chip__remove";
      remove.setAttribute("data-feed-remove", url);
      remove.setAttribute("aria-label", tr("remove", "Remove {host}").replace("{host}", feedHost(url)));
      remove.textContent = "×";

      chip.appendChild(link);
      chip.appendChild(remove);
      feedList.appendChild(chip);
    });
    feedList.hidden = feeds.length === 0;
    if (feedEmpty) feedEmpty.hidden = feeds.length > 0;
  }

  function renderFeedItems(items) {
    if (!feedBox) return;
    feedBox.textContent = "";
    items.slice(0, FEED_MAX_ITEMS).forEach(function (item) {
      var article = document.createElement("article");
      article.className = "feed__item";

      var heading = document.createElement("h3");
      heading.className = "feed__title";
      var link = document.createElement("a");
      link.href = item.link;
      link.textContent = item.title;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      heading.appendChild(link);
      article.appendChild(heading);

      var meta = [];
      if (item.source) meta.push(item.source);
      var date = item.published ? new Date(item.published) : null;
      if (date && !isNaN(date.getTime())) meta.push(date.toLocaleDateString(document.documentElement.lang));
      if (meta.length) {
        var metaNode = document.createElement("p");
        metaNode.className = "feed__meta";
        metaNode.textContent = meta.join(" · ");
        article.appendChild(metaNode);
      }

      if (item.description) {
        var snippet = document.createElement("p");
        snippet.className = "feed__snippet";
        snippet.textContent = item.description;
        article.appendChild(snippet);
      }
      feedBox.appendChild(article);
    });
  }

  function loadFeed() {
    if (!feedBox) return;
    var feeds = readFeeds();
    if (!feeds.length) {
      feedBox.textContent = "";
      return;
    }
    Promise.all(
      feeds.map(function (url) {
        return fetch("/feed?url=" + encodeURIComponent(url))
          .then(function (response) {
            return response.ok ? response.json() : { items: [] };
          })
          .then(function (data) {
            return (Array.isArray(data.items) ? data.items : []).map(function (item) {
              item.source = feedHost(url);
              return item;
            });
          })
          .catch(function () {
            return [];
          });
      })
    ).then(function (lists) {
      var seen = {};
      var items = [];
      lists.forEach(function (list) {
        list.forEach(function (item) {
          if (!item || !item.link || seen[item.link]) return;
          seen[item.link] = true;
          items.push(item);
        });
      });
      items.sort(function (a, b) {
        var left = a.published ? Date.parse(a.published) : 0;
        var right = b.published ? Date.parse(b.published) : 0;
        if (isNaN(left)) left = 0;
        if (isNaN(right)) right = 0;
        return right - left;
      });
      renderFeedItems(items);
    });
  }

  if (feedForm && feedInput) {
    feedForm.addEventListener("submit", function (event) {
      event.preventDefault();
      var url = feedInput.value.trim();
      if (!/^https?:\/\//i.test(url)) {
        feedInput.focus();
        return;
      }
      var feeds = readFeeds();
      if (feeds.indexOf(url) === -1) {
        feeds.push(url);
        writeFeeds(feeds);
      }
      feedInput.value = "";
      renderFeedList();
      loadFeed();
    });
  }

  if (feedList) {
    feedList.addEventListener("click", function (event) {
      var button = event.target.closest("[data-feed-remove]");
      if (!button) return;
      var url = button.getAttribute("data-feed-remove");
      writeFeeds(
        readFeeds().filter(function (item) {
          return item !== url;
        })
      );
      renderFeedList();
      loadFeed();
    });
  }

  renderFeedList();
  loadFeed();

  /* ------------------------------------------------------- the click prior -- */

  // a click on a result makes it more likely to be a relevant result
  document.addEventListener("click", function (event) {
    var link = event.target.closest(".result__title a");
    if (!link) return;
    var url = link.getAttribute("href");
    if (!url || !/^https?:/i.test(url)) return;
    var beacon = new URL("/click", window.location.origin);
    beacon.searchParams.set("url", url);
    if (navigator.sendBeacon) {
      navigator.sendBeacon(beacon.toString());
    } else {
      fetch(beacon.toString(), { method: "POST", keepalive: true }).catch(function () {});
    }
  });

  /* --------------------------------------------------------- the preview -- */

  // hovering a result shows a short preview of the page behind the link
  var previewBox = document.createElement("div");
  previewBox.className = "preview";
  previewBox.hidden = true;
  document.body.appendChild(previewBox);

  var previewTimer = null;
  var previewCache = new Map();
  var previewVersion = 0;

  function escapeHtml(text) {
    var div = document.createElement("div");
    div.textContent = text;
    return div.innerHTML;
  }

  var noPreview =
    '<div class="preview__loading">' + escapeHtml(tr("no-preview", "no preview")) + "</div>";

  function showPreview(url, anchor) {
    var version = ++previewVersion;
    previewBox.innerHTML =
      '<div class="preview__loading">' + escapeHtml(tr("preview-loading", "loading\u2026")) + "</div>";
    previewBox.hidden = false;

    var box = anchor.getBoundingClientRect();
    var top = box.bottom + window.scrollY + 6;
    var left = Math.min(box.left + window.scrollX, window.scrollX + document.documentElement.clientWidth - 420);
    previewBox.style.top = top + "px";
    previewBox.style.left = Math.max(left, window.scrollX + 8) + "px";

    if (previewCache.has(url)) {
      previewBox.innerHTML = previewCache.get(url);
      return;
    }
    fetch("/preview?url=" + encodeURIComponent(url))
      .then(function (response) {
        return response.ok ? response.json() : null;
      })
      .then(function (data) {
        if (!data) {
          if (version === previewVersion) previewBox.innerHTML = noPreview;
          return;
        }
        var html =
          '<div class="preview__title">' + escapeHtml(data.title || "") + "</div>" +
          (data.description ? '<div class="preview__description">' + escapeHtml(data.description) + "</div>" : "") +
          (data.content ? '<div class="preview__content">' + escapeHtml(data.content) + "</div>" : "");
        previewCache.set(url, html);
        if (previewCache.size > 64) previewCache.delete(previewCache.keys().next().value);
        if (version === previewVersion) previewBox.innerHTML = html;
      })
      .catch(function () {
        if (version === previewVersion) previewBox.innerHTML = noPreview;
      });
  }

  function hidePreview() {
    ++previewVersion;
    window.clearTimeout(previewTimer);
    previewBox.hidden = true;
  }
  // the pointer may move from the link onto the preview
  function hidePreviewSoon() {
    window.clearTimeout(previewTimer);
    previewTimer = window.setTimeout(hidePreview, 200);
  }
  previewBox.addEventListener("mouseenter", function () {
    window.clearTimeout(previewTimer);
  });
  previewBox.addEventListener("mouseleave", hidePreviewSoon);
  document.addEventListener("keydown", function (event) {
    if (event.key === "Escape" && !previewBox.hidden) hidePreview();
  });

  function bindResultPreviews(root) {
    Array.prototype.forEach.call(root.querySelectorAll(".result__title a"), function (link) {
      link.addEventListener("mouseenter", function () {
        var url = link.getAttribute("href");
        if (!url || !/^https?:/i.test(url)) return;
        hidePreview();
        previewTimer = window.setTimeout(function () {
          showPreview(url, link);
        }, 450);
      });
      link.addEventListener("mouseleave", hidePreviewSoon);
    });
  }
  document.addEventListener("scroll", hidePreview, { passive: true });

  /* ------------------------------------------------- results highlight -- */

  function initializeResultList(list) {
    bindResultPreviews(list);
    var query = (list.dataset.highlightQuery || "").trim();
    var terms = Array.from(new Set(query.split(/\s+/).filter(function (term) {
      return term.length > 2;
    }))).sort(function (a, b) { return b.length - a.length; });
    if (!terms.length) return;
    // whole words and word prefixes only: "rust" marks "Rustacean", not
    // "trust" (a Unicode-aware start of a word)
    var pattern = new RegExp(
      "(?<![\\p{L}\\p{N}])(" + terms.map(function (term) {
        return term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      }).join("|") + ")",
      "giu"
    );
    // Preserve existing inline elements and build marks from text nodes.
    Array.prototype.forEach.call(list.querySelectorAll(".result__snippet"), function (node) {
      var walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
      var texts = [];
      while (walker.nextNode()) texts.push(walker.currentNode);
      texts.forEach(function (textNode) {
        if (textNode.parentElement.closest("mark")) return;
        var text = textNode.textContent;
        var fragment = document.createDocumentFragment();
        var last = 0;
        var match;
        pattern.lastIndex = 0;
        while ((match = pattern.exec(text)) !== null) {
          if (match.index > last) {
            fragment.appendChild(document.createTextNode(text.slice(last, match.index)));
          }
          var mark = document.createElement("mark");
          mark.textContent = match[0];
          fragment.appendChild(mark);
          last = match.index + match[0].length;
        }
        if (!last) return;
        if (last < text.length) fragment.appendChild(document.createTextNode(text.slice(last)));
        textNode.replaceWith(fragment);
      });
    });
  }
  Array.prototype.forEach.call(document.querySelectorAll("ol.results"), initializeResultList);

  // infinite scroll (the plugin "infiniteScroll"): when the pagination comes
  // into view, the next page is added under a "Page N" heading; the pages go
  // after the related searches of the first page, before the engine status
  var pager = document.querySelector("nav[data-infinite-scroll]");
  if (pager && document.querySelector("ol.results") && "IntersectionObserver" in window) {
    var anchor = document.getElementById("engine-status") || pager;
    var pageStatus = document.createElement("p");
    pageStatus.className = "page-status";
    pageStatus.setAttribute("aria-live", "polite");
    anchor.parentNode.insertBefore(pageStatus, anchor);
    var loadingPage = false;
    var loadNextPage = function () {
      var next = pager.querySelector("a[rel=next]");
      if (loadingPage || !next || new URL(next.href).origin !== window.location.origin) return;
      loadingPage = true;
      var number = new URL(next.href).searchParams.get("pageno");
      pageStatus.textContent = tr("loading", "Loading more results…");
      fetch(next.href, { credentials: "same-origin" })
        .then(function (response) {
          if (!response.ok) throw new Error(String(response.status));
          return response.text();
        })
        .then(function (html) {
          var page = new DOMParser().parseFromString(html, "text/html");
          var list = page.querySelector("ol.results");
          var nextPager = page.querySelector("nav[data-infinite-scroll]");
          pageStatus.textContent = "";
          if (list) {
            var heading = document.createElement("h2");
            heading.className = "page-break";
            heading.textContent = tr("page", "Page {n}").replace("{n}", number);
            pageStatus.before(heading, document.adoptNode(list));
            initializeResultList(list);
            announce(tr("page-loaded", "Page {n} loaded").replace("{n}", number));
          }
          if (list && nextPager) {
            pager.replaceChildren.apply(pager, Array.from(nextPager.childNodes));
          } else {
            pageObserver.disconnect();
            if (list) next.remove();
          }
          loadingPage = false;
        })
        .catch(function () {
          // no automatic retries while the row stays in view: a button
          pageStatus.textContent = tr("page-failed", "Could not load page {n}.").replace("{n}", number) + " ";
          var retry = document.createElement("button");
          retry.type = "button";
          retry.className = "button button--small";
          retry.textContent = tr("retry", "Retry");

          retry.addEventListener("click", function () {
            loadingPage = false;
            loadNextPage();
          });
          pageStatus.appendChild(retry);
        });
    };
    var pageObserver = new IntersectionObserver(
      function (entries) {
        if (entries[0].isIntersecting) loadNextPage();
      },
      { rootMargin: "400px" }
    );
    pageObserver.observe(pager);
  }
})();
