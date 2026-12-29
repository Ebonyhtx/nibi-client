// W2-08: bundled from packages/design-runtime/dist (functions are self-contained for page injection).
(function () {
  function installDesignRuntime(options, inspector, readSignals) {
    const stateKey = "__nibiDesignRuntime";
    const globals = window;
    const existing = globals[stateKey];
    if (existing?.version === options.version) return existing.run({ type: "read-info" });
    existing?.run({ type: "dispose" });

    // 页面 → 宿主：发给自己窗口，固定桥脚本在隔离世界里收下并转给宿主。
    const emit = (event) => window.postMessage({ [options.bridgeKey]: 1, events: [event] }, "*");

    // 浮层：放进 closed shadow root，页面样式影响不到，也不参与命中测试。
    const host = document.createElement("div");
    host.setAttribute("data-nibi-design-runtime", "");
    host.style.cssText =
      "position:fixed;left:0;top:0;width:0;height:0;z-index:2147483647;pointer-events:none";
    const shadow = host.attachShadow({ mode: "closed" });
    const sheet = document.createElement("style");
    sheet.textContent = [
      ".box{position:fixed;box-sizing:border-box;border-radius:4px;pointer-events:none;display:none}",
      ".hover{border:2px solid #2563eb;background:rgba(37,99,235,.10)}",
      ".selected{border:2px solid #7c3aed;background:rgba(124,58,237,.08)}",
      ".badge{position:fixed;display:none;z-index:2;min-width:18px;height:18px;padding:0 5px;box-sizing:border-box;",
      "border-radius:4px;background:#7c3aed;color:#fff;font:600 11px/18px -apple-system,BlinkMacSystemFont,Segoe UI,sans-serif;",
      "text-align:center;white-space:nowrap;pointer-events:none}",
    ].join("");
    const createBox = (className) => {
      const box = document.createElement("div");
      box.className = `box ${className}`;
      shadow.append(box);
      return box;
    };
    shadow.append(sheet);
    const hoverBox = createBox("hover");
    const selectedBoxes = [];
    const selectedBox = (index) => {
      while (selectedBoxes.length <= index) {
        const badge = document.createElement("div");
        badge.className = "badge";
        shadow.append(badge);
        selectedBoxes.push({ box: createBox("selected"), badge });
      }
      return selectedBoxes[index];
    };
    document.documentElement.append(host);

    let mode = "off";
    let hovered = null;
    let selected = [];
    const primary = () => selected[selected.length - 1] ?? null;
    // 被覆盖前页面自己的内联值：撤销时原样恢复（含 !important），原本没有才删（!3450 CR-03）。
    const cssVariableOriginals = new Map();
    let variantStyle = null;
    let activeVariant = null;
    let currentSlide = 0;
    let layoutFrame = 0;
    let stageBoards = [];
    let isStage = false;
    // BFCache 恢复是同一份文档闭包，pagehide 时换令牌避免异步前后重新对上。
    const newDocToken = () => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
    let documentToken = newDocToken();
    const handlePageHide = () => {
      documentToken = newDocToken();
    };
    const isOwnNode = (node) => node === host;
    const isOwnElement = (el) => el.hasAttribute("data-nibi-design-runtime");
    const sourceChildren = (parent) => Array.from(parent.children).filter((c) => !isOwnElement(c));
    const queryOne = (selector) => {
      try {
        return document.querySelector(selector);
      } catch {
        return null;
      }
    };
    const placeBox = (box, el) => {
      const rect = el?.isConnected ? el.getBoundingClientRect() : null;
      if (!rect || rect.width <= 0 || rect.height <= 0) {
        box.style.display = "none";
        return;
      }
      box.style.cssText = `display:block;left:${rect.left}px;top:${rect.top}px;width:${rect.width}px;height:${rect.height}px`;
    };
    const slides = () => Array.from(document.querySelectorAll("section.slide"));
    const readCurrentSlide = (list) => {
      const middle = window.innerHeight / 2;
      const idx = list.findIndex((s) => {
        const r = s.getBoundingClientRect();
        return r.top <= middle && r.bottom > middle;
      });
      return idx >= 0 ? idx : currentSlide;
    };
    const visibleRect = (el) => {
      const r = el?.isConnected ? el.getBoundingClientRect() : null;
      if (!r || r.width <= 0 || r.height <= 0) return null;
      if (r.bottom < 0 || r.right < 0 || r.top > window.innerHeight || r.left > window.innerWidth)
        return null;
      return r;
    };
    const layout = () => {
      layoutFrame = 0;
      placeBox(hoverBox, mode === "off" ? null : hovered);
      const showBoxes = mode === "select";
      selected = selected.filter((el) => el.isConnected);
      for (let i = 0; i < Math.max(selected.length, selectedBoxes.length); i += 1) {
        const { box, badge } = selectedBox(i);
        const el = showBoxes ? (selected[i] ?? null) : null;
        placeBox(box, el);
        const rect = selected.length > 1 ? visibleRect(el) : null;
        badge.style.display = rect ? "block" : "none";
        if (rect) {
          badge.textContent = String(i + 1);
          badge.style.left = `${Math.max(0, rect.left)}px`;
          badge.style.top = `${rect.top >= 20 ? rect.top - 20 : rect.top + 2}px`;
        }
      }
      const list = slides();
      const slideIndex = readCurrentSlide(list);
      if (list.length > 0 && slideIndex !== currentSlide) {
        currentSlide = slideIndex;
        emit({ type: "slide-changed", index: slideIndex, count: list.length });
      }
    };
    const scheduleLayout = () => {
      if (!layoutFrame) layoutFrame = window.requestAnimationFrame(layout);
    };

    const LAYOUT_TAGS = new Set("DIV,MAIN,SECTION,ARTICLE,ASIDE,HEADER,FOOTER,NAV,FORM".split(","));
    const isLayoutContainer = (el) =>
      LAYOUT_TAGS.has(el.tagName) &&
      !Array.from(el.childNodes).some(
        (n) => n.nodeType === Node.TEXT_NODE && Boolean(n.textContent?.trim()),
      );
    const backdropChain = () => {
      const body = document.body;
      if (!body) return [document.documentElement];
      const chain = [document.documentElement, body];
      const bodyRect = body.getBoundingClientRect();
      let node = body;
      while (true) {
        const children = sourceChildren(node);
        if (children.length !== 1 || !isLayoutContainer(children[0])) return chain;
        const rect = children[0].getBoundingClientRect();
        if (
          Math.abs(rect.width - bodyRect.width) > 2 ||
          Math.abs(rect.height - bodyRect.height) > 2
        )
          return chain;
        chain.push(children[0]);
        node = children[0];
      }
    };
    const hasOwnBackground = (el) => {
      const s = getComputedStyle(el);
      return (
        s.backgroundImage !== "none" || !/^rgba\(.*,\s*0\)$|^transparent$/u.test(s.backgroundColor)
      );
    };
    const isLightColor = (color) => {
      const [r = 0, g = 0, b = 0, a = 1] = (color.match(/[\d.]+/gu) ?? []).map(Number);
      return a === 0 || (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255 > 0.55;
    };
    const STAGE_SCAN_LIMIT = 3000;
    const findBoards = () => {
      const boards = [];
      const els = document.body ? document.body.querySelectorAll("*") : [];
      for (let i = 0; i < els.length && i < STAGE_SCAN_LIMIT; i += 1) {
        const el = els[i];
        if (isOwnElement(el) || boards.some((b) => b.contains(el))) continue;
        const r = el.getBoundingClientRect();
        if (
          r.width >= 160 &&
          r.height >= 160 &&
          r.width <= window.innerWidth * 0.7 &&
          hasOwnBackground(el)
        )
          boards.push(el);
      }
      return boards;
    };
    const textOnBackdropIsLight = (boards, chain) => {
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      for (let c = 0; c < STAGE_SCAN_LIMIT; c += 1) {
        const node = walker.nextNode();
        if (!node) return true;
        const parent = node.parentElement;
        if (!parent || !node.textContent?.trim() || parent.getClientRects().length === 0) continue;
        if (boards.some((b) => b.contains(parent))) continue;
        let painted = parent;
        while (painted && !chain.includes(painted) && !hasOwnBackground(painted))
          painted = painted.parentElement;
        if ((!painted || chain.includes(painted)) && !isLightColor(getComputedStyle(parent).color))
          return false;
      }
      return true;
    };
    const isPageBackdrop = (el) =>
      backdropChain().includes(el) ||
      (stageBoards.length > 0 &&
        !stageBoards.some((b) => b.contains(el)) &&
        stageBoards.some((b) => el.contains(b)) &&
        !hasOwnBackground(el));
    const stageStyle = document.createElement("style");
    stageStyle.setAttribute("data-nibi-design-runtime", "");
    // 先撤掉自己注入的透明样式，再按页面原始底色判断（!3450 CR-01）。
    const stageBackdrop = () => {
      stageStyle.remove();
      const chain = backdropChain();
      const boards = findBoards().filter((b) => !chain.includes(b));
      const root = document.documentElement;
      const fits =
        root.scrollHeight <= window.innerHeight + 1 && root.scrollWidth <= window.innerWidth + 1;
      stageBoards = fits && boards.length > 0 && textOnBackdropIsLight(boards, chain) ? boards : [];
      return stageBoards.length > 0 ? chain : null;
    };
    const backdropSelector = (el) => {
      if (el === document.documentElement) return "html";
      if (el === document.body) return "body";
      const p = el.parentElement;
      return `${backdropSelector(p)} > :nth-child(${Array.from(p.children).indexOf(el) + 1})`;
    };
    const updateStage = () => {
      const chain = stageBackdrop();
      const changed = isStage !== (chain !== null);
      isStage = chain !== null;
      stageStyle.textContent = chain
        ? `${chain.map(backdropSelector).join(",")}{background:transparent!important;box-shadow:none!important}`
        : "";
      if (isStage && !stageStyle.isConnected)
        (document.head ?? document.documentElement).append(stageStyle);
      if (!isStage) stageStyle.remove();
      return changed;
    };
    const handleStageResize = () => {
      if (updateStage()) emit({ type: "stage-changed", stageBackdrop: isStage });
    };
    const handleMouseMove = (event) => {
      if (mode === "off" || isOwnNode(event.target) || !(event.target instanceof Element)) return;
      hovered = !event.altKey && isPageBackdrop(event.target) ? null : event.target;
      scheduleLayout();
    };
    const meaningfulTarget = (target) =>
      target.closest("button,a,[role=button],label,summary") ?? target;
    const sourcePath = (el) => {
      const steps = [];
      let node = el;
      while (node !== document.documentElement) {
        const parent = node.parentElement;
        if (!parent) {
          steps.unshift({ tag: "#detached", index: -1, siblings: -1 });
          break;
        }
        const children = sourceChildren(parent);
        steps.unshift({
          tag: node.tagName.toLowerCase(),
          index: children.indexOf(node),
          siblings: children.length,
        });
        node = parent;
      }
      return { steps, id: el.getAttribute("id"), className: el.getAttribute("class") };
    };
    const describe = (el) => {
      const r = el.getBoundingClientRect();
      return {
        element: inspector.collectElement(el),
        editable: inspector.readEditableValues(el),
        kind: inspector.classifyElement(el),
        source: sourcePath(el),
        size: { width: Math.round(r.width), height: Math.round(r.height) },
        styleAttribute: el.getAttribute("style"),
      };
    };
    const setSelected = (next) => {
      selected = next;
      emit({ type: "selection-changed", selections: selected.map(describe) });
      scheduleLayout();
    };
    const handleClick = (event) => {
      if (mode === "off" || !(event.target instanceof Element) || isOwnNode(event.target)) return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      const target = meaningfulTarget(event.target);
      if (!event.altKey && isPageBackdrop(target)) return;
      if (event.shiftKey) {
        setSelected(
          selected.includes(target) ? selected.filter((e) => e !== target) : [...selected, target],
        );
        return;
      }
      setSelected([target]);
    };
    const handleMouseDown = (event) => {
      if (mode === "off" || !(event.target instanceof Element) || isOwnNode(event.target)) return;
      event.preventDefault();
    };
    // 页面能伪造消息，故不再绑定写回型交互事件，仅保留 Escape 退出选择态（!3450 CR-01）。
    const handleKeyDown = (event) => {
      if (mode === "off" || event.key !== "Escape") return;
      event.preventDefault();
      setMode("off");
      emit({ type: "mode-changed", mode: "off" });
    };
    const setMode = (next) => {
      mode = next;
      document.documentElement.style.cursor = next === "off" ? "" : "crosshair";
      if (next === "off") hovered = null;
      scheduleLayout();
    };
    const setElementStyle = (selector, style) => {
      const el = queryOne(selector);
      if (!(el instanceof HTMLElement)) return false;
      if (style === null || style === "") el.removeAttribute("style");
      else el.setAttribute("style", style);
      scheduleLayout();
      return true;
    };
    const RELATED_STYLES = {
      "background-color": ["background"],
      "font-size": ["font"],
      "font-weight": ["font"],
      padding: ["padding-top", "padding-right", "padding-bottom", "padding-left"],
      "border-radius": [
        "border-top-left-radius",
        "border-top-right-radius",
        "border-bottom-right-radius",
        "border-bottom-left-radius",
      ],
    };
    const setElementProperties = (selector, styles) => {
      const el = queryOne(selector);
      if (!(el instanceof HTMLElement)) return false;
      for (const [prop, value] of Object.entries(styles)) {
        const names = Object.hasOwn(RELATED_STYLES, prop)
          ? [prop, ...RELATED_STYLES[prop]]
          : [prop];
        const important = names.some((n) => el.style.getPropertyPriority(n) === "important");
        el.style.setProperty(prop, value, important ? "important" : "");
      }
      scheduleLayout();
      return true;
    };
    const setElementText = (selector, text) => {
      const el = queryOne(selector);
      if (!(el instanceof HTMLElement)) return false;
      if (el.textContent !== text) el.textContent = text;
      scheduleLayout();
      return true;
    };
    const readCssVariables = (names) => {
      const computed = window.getComputedStyle(document.documentElement);
      return names.map((name) => ({ name, value: computed.getPropertyValue(name).trim() }));
    };
    const setCssVariables = (values) => {
      const rootStyle = document.documentElement.style;
      for (const [name, original] of cssVariableOriginals) {
        if (name in values) continue;
        if (original) rootStyle.setProperty(name, original.value, original.priority);
        else rootStyle.removeProperty(name);
        cssVariableOriginals.delete(name);
      }
      for (const [name, value] of Object.entries(values)) {
        if (!name.startsWith("--")) continue;
        if (!cssVariableOriginals.has(name)) {
          const existingVal = rootStyle.getPropertyValue(name);
          cssVariableOriginals.set(
            name,
            existingVal
              ? { value: existingVal, priority: rootStyle.getPropertyPriority(name) }
              : null,
          );
        }
        rootStyle.setProperty(name, value, cssVariableOriginals.get(name)?.priority ?? "");
      }
      scheduleLayout();
    };
    const setVariant = (variant) => {
      variantStyle?.remove();
      variantStyle = null;
      activeVariant = variant;
      if (variant === null) {
        document.documentElement.removeAttribute("data-nibi-active-variant");
      } else {
        variantStyle = document.createElement("style");
        variantStyle.setAttribute("data-nibi-design-runtime", "variant");
        variantStyle.textContent = `body [data-variant]:not([data-variant="${CSS.escape(variant)}"]){display:none !important}`;
        document.head.append(variantStyle);
        document.documentElement.setAttribute("data-nibi-active-variant", variant);
      }
      scheduleLayout();
    };
    const readInfo = () => {
      const list = slides();
      currentSlide = readCurrentSlide(list);
      const signals = readSignals(options.maxCssVariables);
      return {
        pageUrl: location.href,
        pageTitle: document.title,
        isDesignDocument: signals.isDesignDocument,
        variants: signals.variants,
        activeVariant,
        slideCount: list.length,
        currentSlide,
        cssVariables: readCssVariables(signals.cssVariableNames),
        stageBackdrop: (updateStage(), isStage),
      };
    };
    const locateForCapture = (selector) => {
      const el = queryOne(selector);
      if (!el) return null;
      el.scrollIntoView({ block: "nearest", inline: "nearest" });
      host.style.display = "none";
      const box = el.getBoundingClientRect();
      if (inspector.isTextEditable(el)) {
        const range = document.createRange();
        range.selectNodeContents(el);
        const text = range.getBoundingClientRect();
        if (text.width > 0 && text.height > 0 && text.width < box.width * 0.8) {
          const left = Math.max(box.left, text.left - 8);
          const top = Math.max(box.top, text.top - 8);
          const right = Math.min(box.right, text.right + 8);
          const bottom = Math.min(box.bottom, text.bottom + 8);
          return { x: left, y: top, width: right - left, height: bottom - top };
        }
      }
      return { x: box.x, y: box.y, width: box.width, height: box.height };
    };
    const events = [
      [document, "mousemove", handleMouseMove, true],
      [document, "click", handleClick, true],
      [document, "mousedown", handleMouseDown, true],
      [document, "keydown", handleKeyDown, true],
      [window, "scroll", scheduleLayout, { capture: true, passive: true }],
      [window, "resize", scheduleLayout],
      [window, "resize", handleStageResize],
      [window, "pagehide", handlePageHide],
    ];
    const observer = new MutationObserver(scheduleLayout);
    const dispose = () => {
      setMode("off");
      setCssVariables({});
      setVariant(null);
      observer.disconnect();
      stageStyle.remove();
      if (layoutFrame) window.cancelAnimationFrame(layoutFrame);
      for (const [t, type, fn, opt] of events)
        t.removeEventListener(type, fn, Boolean(opt === true || opt?.capture));
      document.documentElement.style.cursor = "";
      host.remove();
      delete globals[stateKey];
    };
    const handlers = {
      "set-mode": (c) => setMode(c.mode),
      "set-selection": (c) => setSelected(c.selectors.map(queryOne).filter((e) => e !== null)),
      "set-element-style": (c) => setElementStyle(c.selector, c.style),
      "set-element-properties": (c) => setElementProperties(c.selector, c.styles),
      "set-element-text": (c) => setElementText(c.selector, c.text),
      "select-parent": () => {
        const cur = primary();
        const p = cur?.parentElement;
        if (!cur || !p || p === document.documentElement || cur === document.body) return false;
        setSelected([...selected.slice(0, -1).filter((e) => e !== p), p]);
        return true;
      },
      "set-css-variables": (c) => setCssVariables(c.values),
      "set-variant": (c) => setVariant(c.variant),
      "go-to-slide": (c) => {
        const target = slides()[c.index];
        target?.scrollIntoView({ block: "start" });
        return Boolean(target);
      },
      "locate-for-capture": (c) => locateForCapture(c.selector),
      "end-capture": () => {
        host.style.display = "";
        scheduleLayout();
      },
      "read-info": () => readInfo(),
      "read-document-token": () => documentToken,
      dispose: () => dispose(),
    };
    const run = (command) => {
      if (!Object.hasOwn(handlers, command.type)) return { ok: false, reason: "invalid" };
      const result = handlers[command.type](command);
      return { ok: true, result: result === undefined ? null : result };
    };
    for (const [t, type, fn, opt] of events) t.addEventListener(type, fn, opt);
    observer.observe(document.documentElement, {
      attributes: true,
      characterData: true,
      childList: true,
      subtree: true,
    });
    globals[stateKey] = { version: options.version, run };
    return { ok: true, result: readInfo() };
  }

  function createElementInspector(options) {
    const truncate = (value, maxLen) => {
      const s = (value ?? "").replace(/\s+/g, " ").trim();
      return s.length > maxLen ? `${s.slice(0, maxLen)}...` : s;
    };
    const hex = (v) =>
      Math.max(0, Math.min(255, Math.round(v)))
        .toString(16)
        .padStart(2, "0");
    const parseAlpha = (v) => (!v ? 1 : v.endsWith("%") ? Number(v.slice(0, -1)) / 100 : Number(v));
    const RGB_RE =
      /^rgba?\(\s*([0-9.]+)(?:,|\s)+([0-9.]+)(?:,|\s)+([0-9.]+)(?:\s*[,/]\s*([0-9.]+%?))?\s*\)$/iu;
    const formatComputedColor = (value) => {
      const norm = value.trim();
      const m = RGB_RE.exec(norm);
      if (!m) return norm;
      const [r, g, b, a] = [Number(m[1]), Number(m[2]), Number(m[3]), parseAlpha(m[4])];
      if ([r, g, b, a].some(Number.isNaN)) return norm;
      return a <= 0 ? "transparent" : `#${hex(r)}${hex(g)}${hex(b)}`.toUpperCase();
    };
    const readStyleSummary = (el) => {
      const s = window.getComputedStyle(el);
      const bg = formatComputedColor(s.backgroundColor);
      return {
        ...(bg !== "transparent" ? { backgroundColor: bg } : {}),
        color: formatComputedColor(s.color),
        display: s.display,
        fontFamily: truncate(s.fontFamily, 160),
        fontSize: s.fontSize,
        fontWeight: s.fontWeight,
      };
    };
    const cssEscape = (v) => window.CSS?.escape?.(v) ?? v.replace(/[^a-zA-Z0-9_-]/g, "\\$&");
    const controlLabel = (el, fallback) =>
      truncate(
        el.getAttribute("aria-label") || el.getAttribute("placeholder") || el.name || fallback,
        options.maxTextChars,
      );
    const readElementText = (el) => {
      if (el instanceof HTMLInputElement)
        return el.type.toLowerCase() === "password"
          ? "[masked password input]"
          : controlLabel(el, el.type);
      if (el instanceof HTMLTextAreaElement) return controlLabel(el, "textarea");
      return truncate(el.innerText || el.textContent, options.maxTextChars);
    };
    const SAME_ROLE = new Set(["button", "img", "main", "form"]);
    const TAG_ROLE = { textarea: "textbox", select: "combobox", nav: "navigation" };
    const getImplicitRole = (el) => {
      const tag = el.tagName.toLowerCase();
      if (tag === "a") return el.hasAttribute("href") ? "link" : "";
      if (tag === "input") {
        const t = (el.getAttribute("type") ?? "text").toLowerCase();
        if (t === "checkbox" || t === "radio") return t;
        if (t === "range") return "slider";
        return t === "button" || t === "submit" || t === "reset" ? "button" : "textbox";
      }
      if (/^h[1-6]$/u.test(tag)) return "heading";
      return SAME_ROLE.has(tag) ? tag : Object.hasOwn(TAG_ROLE, tag) ? TAG_ROLE[tag] : "";
    };
    const getAccessibleName = (el) => {
      const labelledBy = el.getAttribute("aria-labelledby");
      if (labelledBy) {
        const ids = labelledBy
          .split(/\s+/)
          .map((id) => document.getElementById(id)?.textContent ?? "");
        const label = truncate(ids.join(" "), options.maxTextChars);
        if (label) return label;
      }
      const text = ["aria-label", "alt", "title", "placeholder"].find((k) => el.getAttribute(k));
      return truncate(text ? el.getAttribute(text) : readElementText(el), options.maxTextChars);
    };
    const ALLOWED_ATTRS = new Set("id,class,href,src,alt,title,name,type,placeholder".split(","));
    const getAttributes = (el) => {
      const attrs = {};
      for (const attr of Array.from(el.attributes)) {
        const name = attr.name.toLowerCase();
        if ((!ALLOWED_ATTRS.has(name) && !name.startsWith("aria-")) || name === "value") continue;
        attrs[name] = truncate(attr.value, options.maxAttributeChars);
      }
      return attrs;
    };
    const sameTagIndex = (el) => {
      const p = el.parentElement;
      if (!p) return { index: 1, count: 1 };
      const sib = Array.from(p.children).filter((s) => s.tagName === el.tagName);
      return { index: sib.indexOf(el) + 1, count: sib.length };
    };
    const getReadableSelector = (el) => {
      if (el.id) return `#${cssEscape(el.id)}`;
      const parts = [];
      let cur = el;
      while (cur && cur.nodeType === Node.ELEMENT_NODE && parts.length < 8) {
        const tag = cur.tagName.toLowerCase();
        if (cur.id) {
          parts.unshift(`${tag}#${cssEscape(cur.id)}`);
          break;
        }
        const cls = Array.from(cur.classList)
          .filter(Boolean)
          .slice(0, 2)
          .map((c) => `.${cssEscape(c)}`)
          .join("");
        const { index, count } = sameTagIndex(cur);
        parts.unshift(`${tag}${cls}${count > 1 ? `:nth-of-type(${index})` : ""}`);
        cur = cur.parentElement;
      }
      return parts.join(" > ");
    };
    const buildPath = (el, max, rootFmt, segFmt, sep) => {
      const parts = [];
      let cur = el;
      while (cur && cur.nodeType === Node.ELEMENT_NODE && parts.length < max) {
        const tag = cur.tagName.toLowerCase();
        if (!cur.parentElement) {
          parts.unshift(rootFmt(tag));
          break;
        }
        parts.unshift(segFmt(tag, sameTagIndex(cur).index));
        cur = cur.parentElement;
      }
      return parts.join(sep);
    };
    const getUniqueSelector = (el) => {
      const readable = getReadableSelector(el);
      try {
        const m = document.querySelectorAll(readable);
        if (m.length === 1 && m[0] === el) return readable;
      } catch {
        // Fallback to structural selector.
      }
      return buildPath(
        el,
        Infinity,
        (t) => t,
        (t, i) => `${t}:nth-of-type(${i})`,
        " > ",
      );
    };
    const getXPath = (el) =>
      `/${buildPath(
        el,
        12,
        (t) => `/${t}`,
        (t, i) => `${t}[${i}]`,
        "/",
      )}`.replace(/^\/\//u, "/");
    const getNearbyText = (el) => {
      const box =
        el.closest("article, section, main, form, li, tr, dialog") || el.parentElement || el;
      return truncate(box.innerText || box.textContent, options.maxTextChars);
    };
    const getHtmlExcerpt = (el) => {
      const clone = el.cloneNode(true);
      if (!(clone instanceof Element)) return "";
      clone.querySelectorAll("script, style, noscript, template").forEach((n) => n.remove());
      clone.querySelectorAll("input, textarea").forEach((n) => {
        if (n instanceof HTMLInputElement) n.removeAttribute("value");
        if (n instanceof HTMLTextAreaElement) n.textContent = "";
      });
      return truncate(clone.outerHTML, options.maxHtmlChars);
    };
    const collectElement = (el) => {
      const r = el.getBoundingClientRect();
      return {
        pageUrl: location.href,
        pageTitle: document.title,
        tagName: el.tagName.toLowerCase(),
        role: el.getAttribute("role") || getImplicitRole(el) || undefined,
        accessibleName: getAccessibleName(el) || undefined,
        selector: getUniqueSelector(el),
        xpath: getXPath(el),
        text: readElementText(el) || undefined,
        nearbyText: getNearbyText(el) || undefined,
        htmlExcerpt: getHtmlExcerpt(el) || undefined,
        attributes: getAttributes(el),
        rect: { x: r.x, y: r.y, width: r.width, height: r.height },
        style: readStyleSummary(el),
        capturedAt: Date.now(),
      };
    };
    const readEffectiveBackground = (el) => {
      let cur = el;
      while (cur) {
        const color = formatComputedColor(window.getComputedStyle(cur).backgroundColor);
        if (color !== "transparent" && color.startsWith("#")) return color;
        cur = cur.parentElement;
      }
      return null;
    };
    const INLINE_TEXT_TAGS = /^(BR|SPAN|EM|STRONG|B|I|U|S|SMALL|MARK|SUB|SUP|CODE|ABBR|TIME)$/u;
    const isTextEditable = (el) =>
      el instanceof HTMLElement &&
      !/^(INPUT|TEXTAREA|SELECT|IMG|SVG|VIDEO|CANVAS|IFRAME)$/u.test(el.tagName) &&
      Array.from(el.children).every(
        (c) =>
          INLINE_TEXT_TAGS.test(c.tagName) &&
          Array.from(c.children).every((g) => g.tagName === "BR"),
      ) &&
      el.innerText.trim() !== "";
    const readEditableValues = (el) => {
      const s = window.getComputedStyle(el);
      const align =
        s.textAlign === "start" ? "left" : s.textAlign === "end" ? "right" : s.textAlign;
      return {
        text: isTextEditable(el) ? (el.textContent ?? "") : null,
        color: s.color,
        background: s.backgroundColor,
        backgroundColor: readEffectiveBackground(el),
        fontSize: s.fontSize,
        fontWeight: s.fontWeight,
        textAlign: align,
        borderRadius: s.borderTopLeftRadius,
        padding: [s.paddingTop, s.paddingRight, s.paddingBottom, s.paddingLeft].join(" "),
        opacity: s.opacity,
      };
    };
    const classifyElement = (el) => {
      const tag = el.tagName.toLowerCase();
      const role = el.getAttribute("role");
      if (
        tag === "button" ||
        role === "button" ||
        (tag === "input" && /^(button|submit|reset)$/u.test(el.type))
      )
        return "button";
      if (/^(img|svg|picture|video|canvas)$/u.test(tag)) return "image";
      if (/^h[1-6]$/u.test(tag) || role === "heading") return "heading";
      if (tag === "a")
        return formatComputedColor(getComputedStyle(el).backgroundColor) !== "transparent"
          ? "button"
          : "link";
      if (isTextEditable(el)) {
        const s = getComputedStyle(el);
        const bordered = s.borderTopStyle !== "none" && parseFloat(s.borderTopWidth) > 0;
        const painted = formatComputedColor(s.backgroundColor) !== "transparent" || bordered;
        return painted && parseFloat(s.borderTopLeftRadius) > 0 ? "button" : "text";
      }
      return "container";
    };
    return {
      collectElement,
      readStyleSummary,
      readEditableValues,
      classifyElement,
      isTextEditable,
      getUniqueSelector,
      formatComputedColor,
    };
  }

  function readDesignPageSignals(maxCount) {
    const cssVariableNames = [];
    const visit = (rules) => {
      for (const rule of Array.from(rules)) {
        if (cssVariableNames.length >= maxCount) return;
        if (
          rule instanceof CSSStyleRule &&
          /(^|,)\s*(:root|html)\s*(,|$)/u.test(rule.selectorText)
        ) {
          for (const prop of Array.from(rule.style)) {
            if (cssVariableNames.length >= maxCount) return;
            if (prop.startsWith("--") && !cssVariableNames.includes(prop))
              cssVariableNames.push(prop);
          }
        } else if (rule instanceof CSSMediaRule || rule instanceof CSSSupportsRule) {
          visit(rule.cssRules);
        }
      }
    };
    for (const styleSheet of Array.from(document.styleSheets)) {
      try {
        visit(styleSheet.cssRules);
      } catch {
        // 跨域样式表不可读，跳过。
      }
    }
    const variants = [];
    for (const el of Array.from(document.body?.querySelectorAll("[data-variant]") ?? [])) {
      const value = el.getAttribute("data-variant")?.trim();
      if (value && !variants.includes(value)) variants.push(value);
      if (variants.length >= maxCount) break;
    }
    return {
      isDesignDocument: document.documentElement.hasAttribute("data-nibi-design"),
      cssVariableNames,
      variants,
      slideCount: document.querySelectorAll("section.slide").length,
    };
  }

  Object.defineProperty(window, "__nibiDesignHost", {
    configurable: true,
    value: Object.freeze({
      install: () =>
        installDesignRuntime(
          { version: "22", bridgeKey: "__nibiDesign", maxCssVariables: 24 },
          createElementInspector({
            maxTextChars: 4000,
            maxHtmlChars: 6000,
            maxAttributeChars: 500,
          }),
          readDesignPageSignals,
        ),
      signals: () => readDesignPageSignals(24),
      command: (command) => {
        const runtime = window.__nibiDesignRuntime;
        return runtime ? runtime.run(command) : { ok: false, reason: "missing" };
      },
    }),
  });
})();
