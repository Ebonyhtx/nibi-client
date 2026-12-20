// W2-08: bundled from packages/design-runtime/dist (functions are self-contained for page injection).
(function () {
function installDesignRuntime(options, inspector, readSignals) {
    const stateKey = "__nibiDesignRuntime";
    const globals = window;
    const existing = globals[stateKey];
    if (existing?.version === options.version) {
        return existing.run({ type: "read-info" });
    }
    existing?.run({ type: "dispose" });
    // ---- 页面 → 宿主：发给自己窗口，固定 preload 在隔离世界里收下并转给宿主 ----
    const emit = (event) => {
        window.postMessage({ [options.bridgeKey]: 1, events: [event] }, "*");
    };
    // ---- 浮层：放进 closed shadow root，页面样式影响不到，也不参与命中测试 ----
    const host = document.createElement("div");
    host.setAttribute("data-nibi-design-runtime", "");
    Object.assign(host.style, {
        position: "fixed",
        left: "0",
        top: "0",
        width: "0",
        height: "0",
        zIndex: "2147483647",
        pointerEvents: "none",
    });
    const shadow = host.attachShadow({ mode: "closed" });
    const sheet = document.createElement("style");
    sheet.textContent = [
        ".box{position:fixed;box-sizing:border-box;border-radius:4px;pointer-events:none;display:none}",
        ".hover{border:2px solid #2563eb;background:rgba(37,99,235,.10)}",
        ".selected{border:2px solid #7c3aed;background:rgba(124,58,237,.08)}",
        // 多选时的序号：贴在选中框左上角外侧（放不下时放进框里），压在所有框上面，不会被后画的框盖住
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
    // 选中框按需加：每个选中元素一个框 + 一个序号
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
    /** 选中集合，最后一个是主选中（属性面板显示它的值） */
    let selected = [];
    const primary = () => selected[selected.length - 1] ?? null;
    // 被覆盖前页面自己的内联值：撤销时原样恢复（含 !important），原本没有才删（!3450 CR-03）
    const cssVariableOriginals = new Map();
    let variantStyle = null;
    let activeVariant = null;
    let currentSlide = 0;
    let layoutFrame = 0;
    // 每份文档装一次运行时：同地址刷新或导航回来也会换一个新令牌。页面被放进往返缓存（BFCache）时也换：
    // 从缓存恢复的是同一份文档、同一个闭包，不换的话异步操作前后读到的令牌会重新对上（!3450 需要确认）
    const newDocumentToken = () => `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`;
    let documentToken = newDocumentToken();
    const handlePageHide = () => {
        documentToken = newDocumentToken();
    };
    const isOwnNode = (node) => node === host;
    const queryOne = (selector) => {
        try {
            return document.querySelector(selector);
        }
        catch {
            return null;
        }
    };
    const placeBox = (box, element) => {
        const rect = element?.isConnected ? element.getBoundingClientRect() : null;
        if (!rect || rect.width <= 0 || rect.height <= 0) {
            box.style.display = "none";
            return;
        }
        Object.assign(box.style, {
            display: "block",
            left: `${rect.left}px`,
            top: `${rect.top}px`,
            width: `${rect.width}px`,
            height: `${rect.height}px`,
        });
    };
    const slides = () => Array.from(document.querySelectorAll("section.slide"));
    const readCurrentSlide = (list) => {
        const middle = window.innerHeight / 2;
        const index = list.findIndex((slide) => {
            const rect = slide.getBoundingClientRect();
            return rect.top <= middle && rect.bottom > middle;
        });
        return index >= 0 ? index : currentSlide;
    };
    const visibleRect = (element) => {
        const rect = element?.isConnected ? element.getBoundingClientRect() : null;
        if (!rect || rect.width <= 0 || rect.height <= 0)
            return null;
        if (rect.bottom < 0 ||
            rect.right < 0 ||
            rect.top > window.innerHeight ||
            rect.left > window.innerWidth)
            return null;
        return rect;
    };
    const layout = () => {
        layoutFrame = 0;
        placeBox(hoverBox, mode === "off" ? null : hovered);
        const showBoxes = mode === "select";
        selected = selected.filter((element) => element.isConnected);
        for (let index = 0; index < Math.max(selected.length, selectedBoxes.length); index += 1) {
            const { box, badge } = selectedBox(index);
            const element = showBoxes ? (selected[index] ?? null) : null;
            placeBox(box, element);
            const rect = selected.length > 1 ? visibleRect(element) : null;
            badge.style.display = rect ? "block" : "none";
            if (rect) {
                badge.textContent = String(index + 1);
                const outside = rect.top >= 20;
                Object.assign(badge.style, {
                    left: `${Math.max(0, rect.left)}px`,
                    top: `${outside ? rect.top - 20 : rect.top + 2}px`,
                });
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
        if (!layoutFrame)
            layoutFrame = window.requestAnimationFrame(layout);
    };
    // 页面背景：<html>、<body>，以及从 body 一路唯一子元素下来、和 body 一样大的外层容器（设计稿常把整页底色画在这里）。
    // 点它不选中、悬停也不画框，否则一点空白处就选中整页、盖住想调的元素（11-05 体验反馈）。按住 Option / Alt 仍能选中它改底色。
    const LAYOUT_TAGS = new Set([
        "DIV",
        "MAIN",
        "SECTION",
        "ARTICLE",
        "ASIDE",
        "HEADER",
        "FOOTER",
        "NAV",
        "FORM",
    ]);
    const isLayoutContainer = (element) => LAYOUT_TAGS.has(element.tagName) &&
        !Array.from(element.childNodes).some((node) => node.nodeType === Node.TEXT_NODE && Boolean(node.textContent?.trim()));
    const backdropChain = () => {
        const body = document.body;
        if (!body)
            return [document.documentElement];
        const chain = [document.documentElement, body];
        const bodyRect = body.getBoundingClientRect();
        let node = body;
        while (true) {
            const children = sourceChildren(node);
            if (children.length !== 1)
                return chain;
            const child = children[0];
            // 只穿过布局容器：标题、段落、按钮、图片这类内容，或自己直接带文字的元素，是用户要选的东西，不是背景（!3450 CR-03）
            if (!isLayoutContainer(child))
                return chain;
            const rect = child.getBoundingClientRect();
            if (Math.abs(rect.width - bodyRect.width) > 2 ||
                Math.abs(rect.height - bodyRect.height) > 2) {
                return chain;
            }
            chain.push(child);
            node = child;
        }
    };
    // 舞台式页面：页面底色上摆着几块自带底色的画板（常见是并排的手机稿），而直接落在底色上的文字在深色画布上也看得清。
    // 设计模式里把这层底色在预览里设成透明，画板直接落在宿主的画布上，不再「画布里套一块页面底」（11-05 体验反馈）。
    // 落地页这类整页就是画板的（深色标题直接压在浅底上）不算，保持原样。只改预览，不动源码。
    const hasOwnBackground = (element) => {
        const style = getComputedStyle(element);
        return (style.backgroundImage !== "none" ||
            !/^rgba\(.*,\s*0\)$|^transparent$/u.test(style.backgroundColor));
    };
    const isLightColor = (color) => {
        const [r = 0, g = 0, b = 0, a = 1] = (color.match(/[\d.]+/gu) ?? []).map(Number);
        return a === 0 || (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255 > 0.55;
    };
    const STAGE_SCAN_LIMIT = 3000;
    const findBoards = () => {
        const boards = [];
        const elements = document.body ? document.body.querySelectorAll("*") : [];
        for (let index = 0; index < elements.length && index < STAGE_SCAN_LIMIT; index += 1) {
            const element = elements[index];
            if (isOwnElement(element) || boards.some((board) => board.contains(element)))
                continue;
            const rect = element.getBoundingClientRect();
            if (rect.width >= 160 &&
                rect.height >= 160 &&
                rect.width <= window.innerWidth * 0.7 &&
                hasOwnBackground(element)) {
                boards.push(element);
            }
        }
        return boards;
    };
    // 不在画板里的文字都要在深色画布上看得清（文字所在元素往上找到画板或有底色的元素之前，都算落在页面底上）
    const textOnBackdropIsLight = (boards, chain) => {
        const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
        for (let count = 0; count < STAGE_SCAN_LIMIT; count += 1) {
            const node = walker.nextNode();
            if (!node)
                return true;
            const parent = node.parentElement;
            // 没渲染出来的文字（display: none 的说明、<script> 源码）不算
            if (!parent || !node.textContent?.trim() || parent.getClientRects().length === 0)
                continue;
            if (boards.some((board) => board.contains(parent)))
                continue;
            // 往上找最近的有底色元素；找到的是背景链里的（马上要设成透明），文字就等于直接压在画布上（!3450 CR-01）
            let painted = parent;
            while (painted && !chain.includes(painted) && !hasOwnBackground(painted)) {
                painted = painted.parentElement;
            }
            const onBackdrop = !painted || chain.includes(painted);
            if (onBackdrop && !isLightColor(getComputedStyle(parent).color))
                return false;
        }
        return true;
    };
    let stageBoards = [];
    // 舞台页里的页面背景：html / body / 撑满的外层容器，以及包着画板、自己没有底色的布局容器
    const isPageBackdrop = (element) => backdropChain().includes(element) ||
        (stageBoards.length > 0 &&
            !stageBoards.some((board) => board.contains(element)) &&
            stageBoards.some((board) => element.contains(board)) &&
            !hasOwnBackground(element));
    // 按页面原始底色判断：先撤掉自己注入的透明样式，否则下一次判断会把上一次的结果当成页面本来的样子（!3450 CR-01）
    const stageBackdrop = () => {
        stageStyle.remove();
        const chain = backdropChain();
        const boards = findBoards().filter((board) => !chain.includes(board));
        // 内容要滚动（超出视口）就不算舞台页：页面底透明后视口边界看不见，超出视口的画板会像被凭空截断（11-05 实机）
        const root = document.documentElement;
        const fitsViewport = root.scrollHeight <= window.innerHeight + 1 && root.scrollWidth <= window.innerWidth + 1;
        stageBoards =
            fitsViewport && boards.length > 0 && textOnBackdropIsLight(boards, chain) ? boards : [];
        return stageBoards.length > 0 ? chain : null;
    };
    const stageStyle = document.createElement("style");
    stageStyle.setAttribute("data-nibi-design-runtime", "");
    const backdropSelector = (element) => {
        if (element === document.documentElement)
            return "html";
        if (element === document.body)
            return "body";
        const parent = element.parentElement;
        return `${backdropSelector(parent)} > :nth-child(${Array.from(parent.children).indexOf(element) + 1})`;
    };
    let isStage = false;
    const updateStage = () => {
        const chain = stageBackdrop();
        const changed = isStage !== (chain !== null);
        isStage = chain !== null;
        stageStyle.textContent = chain
            ? `${chain.map(backdropSelector).join(",")}{background:transparent!important;box-shadow:none!important}`
            : "";
        if (isStage && !stageStyle.isConnected)
            (document.head ?? document.documentElement).append(stageStyle);
        if (!isStage)
            stageStyle.remove();
        return changed;
    };
    // resize 后跨过阈值：告诉宿主同步外框与 webview 底色（只影响外观，页面伪造也写不了源码，!3450 CR-02）
    const handleStageResize = () => {
        if (updateStage())
            emit({ type: "stage-changed", stageBackdrop: isStage });
    };
    const handleMouseMove = (event) => {
        if (mode === "off" || isOwnNode(event.target) || !(event.target instanceof Element))
            return;
        hovered = !event.altKey && isPageBackdrop(event.target) ? null : event.target;
        scheduleLayout();
    };
    // 点到按钮 / 链接里的文字或图标时，选中按钮本身（设计师心里点的是按钮）
    const meaningfulTarget = (target) => target.closest("button,a,[role=button],label,summary") ?? target;
    const isOwnElement = (element) => element.hasAttribute("data-nibi-design-runtime");
    const sourceChildren = (parent) => Array.from(parent.children).filter((child) => !isOwnElement(child));
    // 元素在源码里的位置：从 <html> 往下每级的标签、序号、兄弟数（运行时自己的节点不算）。
    // 走不到 <html>（shadow DOM 里的元素）时给一级不可能对上的路径，宿主写回时自然找不到。
    const sourcePath = (element) => {
        const steps = [];
        let node = element;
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
        return { steps, id: element.getAttribute("id"), className: element.getAttribute("class") };
    };
    const describe = (element) => {
        const rect = element.getBoundingClientRect();
        return {
            element: inspector.collectElement(element),
            editable: inspector.readEditableValues(element),
            kind: inspector.classifyElement(element),
            source: sourcePath(element),
            size: { width: Math.round(rect.width), height: Math.round(rect.height) },
            styleAttribute: element.getAttribute("style"),
        };
    };
    const reportSelection = () => {
        emit({ type: "selection-changed", selections: selected.map(describe) });
        scheduleLayout();
    };
    const setSelected = (next) => {
        selected = next;
        reportSelection();
    };
    const handleClick = (event) => {
        if (mode === "off" || !(event.target instanceof Element) || isOwnNode(event.target))
            return;
        event.preventDefault();
        event.stopPropagation();
        event.stopImmediatePropagation();
        const target = meaningfulTarget(event.target);
        // 点到页面背景什么都不变：不选中它，也不清掉已选的（清掉会把输入框里正在描述的元素引用一起撤掉）
        if (!event.altKey && isPageBackdrop(target))
            return;
        // Shift + 点击：加进 / 移出选中（像 Figma）；普通点击替换选中
        if (event.shiftKey) {
            setSelected(selected.includes(target)
                ? selected.filter((element) => element !== target)
                : [...selected, target]);
            return;
        }
        // 已经是唯一选中也重新上报：引用随消息发出后，再点同一元素要能重新引用进输入框（宿主对账，不会重复加）
        setSelected([target]);
    };
    // 点选时按下鼠标不让浏览器开始选文字：Shift + 点击多选会把两次点击之间的文字整段选中（11-05 反馈）
    const handleMouseDown = (event) => {
        if (mode === "off" || !(event.target instanceof Element) || isOwnNode(event.target))
            return;
        event.preventDefault();
    };
    // Bugfix（!3450 CR-01）：页面能伪造发给宿主的消息，所以页面这边不再有任何会引起写回的事件
    //（以前的双击改字 / 拖圆点改留白 / 页面里的 Cmd+Z 都改到宿主侧：面板字段、main 的可信键盘事件）。
    const handleKeyDown = (event) => {
        if (mode === "off" || event.key !== "Escape")
            return;
        event.preventDefault();
        setMode("off");
        emit({ type: "mode-changed", mode: "off" });
    };
    const setMode = (next) => {
        mode = next;
        document.documentElement.style.cursor = next === "off" ? "" : "crosshair";
        if (next === "off")
            hovered = null;
        scheduleLayout();
    };
    const setElementStyle = (selector, style) => {
        const element = queryOne(selector);
        if (!(element instanceof HTMLElement))
            return false;
        if (style === null || style === "")
            element.removeAttribute("style");
        else
            element.setAttribute("style", style);
        scheduleLayout();
        return true;
    };
    const setElementProperties = (selector, styles) => {
        const element = queryOne(selector);
        if (!(element instanceof HTMLElement))
            return false;
        // 预览也保留原来的 !important，和写回的源码一致（!3450 CR-01）：自己或相关的简写 / 分项带 !important 就按 important 设（SG-01）
        // 与 sourceEdit 的 RELATED_STYLE_PROPERTIES 是同一份；这里随运行时 toString 注入，不能 import
        const related = {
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
        for (const [property, value] of Object.entries(styles)) {
            const important = [property, ...(related[property] ?? [])].some((name) => element.style.getPropertyPriority(name) === "important");
            element.style.setProperty(property, value, important ? "important" : "");
        }
        scheduleLayout();
        return true;
    };
    const setElementText = (selector, text) => {
        const element = queryOne(selector);
        if (!(element instanceof HTMLElement))
            return false;
        if (element.textContent !== text)
            element.textContent = text;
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
            if (name in values)
                continue;
            if (original)
                rootStyle.setProperty(name, original.value, original.priority);
            else
                rootStyle.removeProperty(name);
            cssVariableOriginals.delete(name);
        }
        for (const [name, value] of Object.entries(values)) {
            if (!name.startsWith("--"))
                continue;
            if (!cssVariableOriginals.has(name)) {
                const existing = rootStyle.getPropertyValue(name);
                cssVariableOriginals.set(name, existing ? { value: existing, priority: rootStyle.getPropertyPriority(name) } : null);
            }
            // 原值带 !important 时预览也要带，否则盖不过它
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
        }
        else {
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
        const element = queryOne(selector);
        if (!element)
            return null;
        element.scrollIntoView({ block: "nearest", inline: "nearest" });
        host.style.display = "none";
        const box = element.getBoundingClientRect();
        // 标题、段落这类块级文字元素占满整行，文字只在一侧：截文字实际占的范围（四周留一点），
        // 否则截图大半是空白，输入框里按中间裁的缩略图看起来就是一张白图
        if (inspector.isTextEditable(element)) {
            const range = document.createRange();
            range.selectNodeContents(element);
            const text = range.getBoundingClientRect();
            if (text.width > 0 && text.height > 0 && text.width < box.width * 0.8) {
                const pad = 8;
                const left = Math.max(box.left, text.left - pad);
                const top = Math.max(box.top, text.top - pad);
                const right = Math.min(box.right, text.right + pad);
                const bottom = Math.min(box.bottom, text.bottom + pad);
                return { x: left, y: top, width: right - left, height: bottom - top };
            }
        }
        return { x: box.x, y: box.y, width: box.width, height: box.height };
    };
    const observer = new MutationObserver(scheduleLayout);
    const dispose = () => {
        setMode("off");
        setCssVariables({});
        setVariant(null);
        observer.disconnect();
        stageStyle.remove();
        window.removeEventListener("resize", handleStageResize);
        if (layoutFrame)
            window.cancelAnimationFrame(layoutFrame);
        document.removeEventListener("mousemove", handleMouseMove, true);
        document.removeEventListener("click", handleClick, true);
        document.removeEventListener("mousedown", handleMouseDown, true);
        document.removeEventListener("keydown", handleKeyDown, true);
        window.removeEventListener("scroll", scheduleLayout, true);
        window.removeEventListener("resize", scheduleLayout);
        window.removeEventListener("pagehide", handlePageHide);
        document.documentElement.style.cursor = "";
        host.remove();
        delete globals[stateKey];
    };
    const run = (command) => {
        switch (command.type) {
            case "set-mode":
                setMode(command.mode);
                return { ok: true, result: null };
            case "set-selection": {
                const elements = command.selectors
                    .map(queryOne)
                    .filter((element) => element !== null);
                setSelected(elements);
                return { ok: true, result: null };
            }
            case "set-element-style":
                return { ok: true, result: setElementStyle(command.selector, command.style) };
            case "set-element-properties":
                return { ok: true, result: setElementProperties(command.selector, command.styles) };
            case "set-element-text":
                return { ok: true, result: setElementText(command.selector, command.text) };
            case "select-parent": {
                const current = primary();
                const parent = current?.parentElement;
                if (!current || !parent || parent === document.documentElement || current === document.body)
                    return { ok: true, result: false };
                setSelected([...selected.slice(0, -1).filter((element) => element !== parent), parent]);
                return { ok: true, result: true };
            }
            case "set-css-variables":
                setCssVariables(command.values);
                return { ok: true, result: null };
            case "set-variant":
                setVariant(command.variant);
                return { ok: true, result: null };
            case "go-to-slide": {
                const target = slides()[command.index];
                target?.scrollIntoView({ block: "start" });
                return { ok: true, result: Boolean(target) };
            }
            case "locate-for-capture":
                return { ok: true, result: locateForCapture(command.selector) };
            case "end-capture":
                host.style.display = "";
                scheduleLayout();
                return { ok: true, result: null };
            case "read-info":
                return { ok: true, result: readInfo() };
            case "read-document-token":
                return { ok: true, result: documentToken };
            case "dispose":
                dispose();
                return { ok: true, result: null };
            default:
                return { ok: false, reason: "invalid" };
        }
    };
    document.addEventListener("mousemove", handleMouseMove, true);
    document.addEventListener("click", handleClick, true);
    document.addEventListener("mousedown", handleMouseDown, true);
    document.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("scroll", scheduleLayout, { capture: true, passive: true });
    window.addEventListener("resize", scheduleLayout);
    window.addEventListener("resize", handleStageResize);
    window.addEventListener("pagehide", handlePageHide);
    observer.observe(document.documentElement, {
        attributes: true,
        characterData: true,
        childList: true,
        subtree: true,
    });
    globals[stateKey] = { version: options.version, run };
    return { ok: true, result: readInfo() };
}
const DEFAULT_ELEMENT_INSPECTOR_OPTIONS = {
    maxTextChars: 4_000,
    maxHtmlChars: 6_000,
    maxAttributeChars: 500,
};
function createElementInspector(options) {
    const truncate = (value, maxLength) => {
        const normalized = (value ?? "").replace(/\s+/g, " ").trim();
        return normalized.length > maxLength ? `${normalized.slice(0, maxLength)}...` : normalized;
    };
    const clampColorChannel = (value) => Math.max(0, Math.min(255, Math.round(value)));
    const toHexColor = (red, green, blue) => `#${[red, green, blue]
        .map((channel) => clampColorChannel(channel).toString(16).padStart(2, "0"))
        .join("")
        .toUpperCase()}`;
    const parseAlpha = (value) => {
        if (!value)
            return 1;
        if (value.endsWith("%"))
            return Number(value.slice(0, -1)) / 100;
        return Number(value);
    };
    const formatComputedColor = (value) => {
        const normalized = value.trim();
        const match = /^rgba?\(\s*([0-9.]+)(?:,|\s)+([0-9.]+)(?:,|\s)+([0-9.]+)(?:\s*[,/]\s*([0-9.]+%?))?\s*\)$/iu.exec(normalized);
        if (!match)
            return normalized;
        const redValue = match[1];
        const greenValue = match[2];
        const blueValue = match[3];
        if (!redValue || !greenValue || !blueValue)
            return normalized;
        const red = Number(redValue);
        const green = Number(greenValue);
        const blue = Number(blueValue);
        const alpha = parseAlpha(match[4]);
        if ([red, green, blue, alpha].some((channel) => Number.isNaN(channel)))
            return normalized;
        if (alpha <= 0)
            return "transparent";
        return toHexColor(red, green, blue);
    };
    const readStyleSummary = (element) => {
        const style = window.getComputedStyle(element);
        const backgroundColor = formatComputedColor(style.backgroundColor);
        return {
            ...(backgroundColor !== "transparent" ? { backgroundColor } : {}),
            color: formatComputedColor(style.color),
            display: style.display,
            fontFamily: truncate(style.fontFamily, 160),
            fontSize: style.fontSize,
            fontWeight: style.fontWeight,
        };
    };
    const cssEscape = (value) => {
        const escape = window.CSS?.escape;
        if (escape)
            return escape(value);
        return value.replace(/[^a-zA-Z0-9_-]/g, "\\$&");
    };
    const readElementText = (element) => {
        if (element instanceof HTMLInputElement) {
            if (element.type.toLowerCase() === "password")
                return "[masked password input]";
            return truncate(element.getAttribute("aria-label") ||
                element.getAttribute("placeholder") ||
                element.name ||
                element.type, options.maxTextChars);
        }
        if (element instanceof HTMLTextAreaElement) {
            return truncate(element.getAttribute("aria-label") ||
                element.getAttribute("placeholder") ||
                element.name ||
                "textarea", options.maxTextChars);
        }
        return truncate(element.innerText || element.textContent, options.maxTextChars);
    };
    const getImplicitRole = (element) => {
        const tagName = element.tagName.toLowerCase();
        if (tagName === "button")
            return "button";
        if (tagName === "a" && element.hasAttribute("href"))
            return "link";
        if (tagName === "img")
            return "img";
        if (tagName === "input") {
            const type = (element.getAttribute("type") ?? "text").toLowerCase();
            if (type === "checkbox")
                return "checkbox";
            if (type === "radio")
                return "radio";
            if (type === "range")
                return "slider";
            if (type === "button" || type === "submit" || type === "reset")
                return "button";
            return "textbox";
        }
        if (tagName === "textarea")
            return "textbox";
        if (tagName === "select")
            return "combobox";
        if (tagName === "nav")
            return "navigation";
        if (tagName === "main")
            return "main";
        if (tagName === "form")
            return "form";
        if (/^h[1-6]$/u.test(tagName))
            return "heading";
        return "";
    };
    const getAccessibleName = (element) => {
        const labelledBy = element.getAttribute("aria-labelledby");
        if (labelledBy) {
            const label = labelledBy
                .split(/\s+/)
                .map((id) => document.getElementById(id)?.textContent ?? "")
                .join(" ");
            const normalizedLabel = truncate(label, options.maxTextChars);
            if (normalizedLabel)
                return normalizedLabel;
        }
        return truncate(element.getAttribute("aria-label") ||
            element.getAttribute("alt") ||
            element.getAttribute("title") ||
            element.getAttribute("placeholder") ||
            readElementText(element), options.maxTextChars);
    };
    const getAttributes = (element) => {
        const attributes = {};
        for (const attribute of Array.from(element.attributes)) {
            const name = attribute.name.toLowerCase();
            const allowed = name === "id" ||
                name === "class" ||
                name === "href" ||
                name === "src" ||
                name === "alt" ||
                name === "title" ||
                name === "name" ||
                name === "type" ||
                name === "placeholder" ||
                name.startsWith("aria-");
            if (!allowed || name === "value")
                continue;
            attributes[name] = truncate(attribute.value, options.maxAttributeChars);
        }
        return attributes;
    };
    const sameTagIndex = (element) => {
        const parent = element.parentElement;
        if (!parent)
            return { index: 1, count: 1 };
        const siblings = Array.from(parent.children).filter((sibling) => sibling.tagName === element.tagName);
        return { index: siblings.indexOf(element) + 1, count: siblings.length };
    };
    /** 可读选择器：最近的 id 祖先为锚点，每层带前两个 class，同名兄弟才加 :nth-of-type。 */
    const getReadableSelector = (element) => {
        if (element.id)
            return `#${cssEscape(element.id)}`;
        const parts = [];
        let current = element;
        while (current && current.nodeType === Node.ELEMENT_NODE && parts.length < 8) {
            const tagName = current.tagName.toLowerCase();
            if (current.id) {
                parts.unshift(`${tagName}#${cssEscape(current.id)}`);
                break;
            }
            const classNames = Array.from(current.classList)
                .filter(Boolean)
                .slice(0, 2)
                .map((className) => `.${cssEscape(className)}`)
                .join("");
            const { index, count } = sameTagIndex(current);
            parts.unshift(`${tagName}${classNames}${count > 1 ? `:nth-of-type(${index})` : ""}`);
            current = current.parentElement;
        }
        return parts.join(" > ");
    };
    /** 从 html 起逐层 :nth-of-type 的完整路径；可读选择器不唯一时用它保证能重新定位到同一个元素。 */
    const getStructuralSelector = (element) => {
        const parts = [];
        let current = element;
        while (current && current.nodeType === Node.ELEMENT_NODE) {
            const tagName = current.tagName.toLowerCase();
            if (!current.parentElement) {
                parts.unshift(tagName);
                break;
            }
            parts.unshift(`${tagName}:nth-of-type(${sameTagIndex(current).index})`);
            current = current.parentElement;
        }
        return parts.join(" > ");
    };
    const matchesOnly = (selector, element) => {
        try {
            const matches = document.querySelectorAll(selector);
            return matches.length === 1 && matches[0] === element;
        }
        catch {
            return false;
        }
    };
    const getUniqueSelector = (element) => {
        const readable = getReadableSelector(element);
        return matchesOnly(readable, element) ? readable : getStructuralSelector(element);
    };
    const getXPath = (element) => {
        const parts = [];
        let current = element;
        while (current && current.nodeType === Node.ELEMENT_NODE && parts.length < 12) {
            const tagName = current.tagName.toLowerCase();
            if (!current.parentElement) {
                parts.unshift(`/${tagName}`);
                break;
            }
            parts.unshift(`${tagName}[${sameTagIndex(current).index}]`);
            current = current.parentElement;
        }
        return `/${parts.join("/")}`.replace(/^\/\//u, "/");
    };
    const getNearbyText = (element) => {
        const container = element.closest("article, section, main, form, li, tr, dialog") ||
            element.parentElement ||
            element;
        return truncate(container.innerText || container.textContent, options.maxTextChars);
    };
    const getHtmlExcerpt = (element) => {
        const clone = element.cloneNode(true);
        if (!(clone instanceof Element))
            return "";
        clone.querySelectorAll("script, style, noscript, template").forEach((node) => {
            node.remove();
        });
        clone.querySelectorAll("input, textarea").forEach((node) => {
            if (node instanceof HTMLInputElement)
                node.removeAttribute("value");
            if (node instanceof HTMLTextAreaElement)
                node.textContent = "";
        });
        return truncate(clone.outerHTML, options.maxHtmlChars);
    };
    const rectToPlainObject = (rect) => ({
        x: rect.x,
        y: rect.y,
        width: rect.width,
        height: rect.height,
    });
    const collectElement = (element) => ({
        pageUrl: location.href,
        pageTitle: document.title,
        tagName: element.tagName.toLowerCase(),
        role: element.getAttribute("role") || getImplicitRole(element) || undefined,
        accessibleName: getAccessibleName(element) || undefined,
        selector: getUniqueSelector(element),
        xpath: getXPath(element),
        text: readElementText(element) || undefined,
        nearbyText: getNearbyText(element) || undefined,
        htmlExcerpt: getHtmlExcerpt(element) || undefined,
        attributes: getAttributes(element),
        rect: rectToPlainObject(element.getBoundingClientRect()),
        style: readStyleSummary(element),
        capturedAt: Date.now(),
    });
    const readEffectiveBackground = (element) => {
        let current = element;
        while (current) {
            const color = formatComputedColor(window.getComputedStyle(current).backgroundColor);
            if (color !== "transparent" && color.startsWith("#"))
                return color;
            current = current.parentElement;
        }
        return null;
    };
    const INLINE_TEXT_TAGS = /^(BR|SPAN|EM|STRONG|B|I|U|S|SMALL|MARK|SUB|SUP|CODE|ABBR|TIME)$/u;
    const isTextEditable = (element) => element instanceof HTMLElement &&
        !/^(INPUT|TEXTAREA|SELECT|IMG|SVG|VIDEO|CANVAS|IFRAME)$/u.test(element.tagName) &&
        Array.from(element.children).every((child) => INLINE_TEXT_TAGS.test(child.tagName) &&
            Array.from(child.children).every((grandchild) => grandchild.tagName === "BR")) &&
        element.innerText.trim() !== "";
    const readEditableValues = (element) => {
        const style = window.getComputedStyle(element);
        const align = style.textAlign === "start" ? "left" : style.textAlign === "end" ? "right" : style.textAlign;
        return {
            text: isTextEditable(element) ? (element.textContent ?? "") : null,
            // 原样给 computed 值（rgb / rgba）：面板要读出不透明度，转十六进制会丢掉 alpha
            color: style.color,
            background: style.backgroundColor,
            backgroundColor: readEffectiveBackground(element),
            fontSize: style.fontSize,
            fontWeight: style.fontWeight,
            textAlign: align,
            borderRadius: style.borderTopLeftRadius,
            padding: [style.paddingTop, style.paddingRight, style.paddingBottom, style.paddingLeft].join(" "),
            opacity: style.opacity,
        };
    };
    const classifyElement = (element) => {
        const tag = element.tagName.toLowerCase();
        const role = element.getAttribute("role");
        if (tag === "button" ||
            role === "button" ||
            (tag === "input" && /^(button|submit|reset)$/u.test(element.type)))
            return "button";
        if (tag === "img" || tag === "svg" || tag === "picture" || tag === "video" || tag === "canvas")
            return "image";
        if (/^h[1-6]$/u.test(tag) || role === "heading")
            return "heading";
        if (tag === "a") {
            // 有背景色的链接在设计上就是按钮
            const background = formatComputedColor(window.getComputedStyle(element).backgroundColor);
            return background !== "transparent" ? "button" : "link";
        }
        if (isTextEditable(element)) {
            const style = window.getComputedStyle(element);
            // 叶子元素自带背景和圆角（span.btn 一类）也按按钮处理
            const background = formatComputedColor(style.backgroundColor);
            const bordered = style.borderTopStyle !== "none" && parseFloat(style.borderTopWidth) > 0;
            if ((background !== "transparent" || bordered) && parseFloat(style.borderTopLeftRadius) > 0)
                return "button";
            return "text";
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
/** 序列化成页面里可执行的表达式；求值结果是 ElementInspector。 */
function buildElementInspectorExpression(options = {}) {
    return `(${createElementInspector.toString()})(${JSON.stringify({
        ...DEFAULT_ELEMENT_INSPECTOR_OPTIONS,
        ...options,
    })})`;
}
// 读设计稿信号：data-nibi-design 标记、:root / html 规则里声明的 CSS 变量名、data-variant 方案、section.slide。
// 宿主据此决定设计工具要不要自动出现；运行时的 read-info 也用它，两边口径一致。
// 经 `.toString()` 注入页面，函数体只能用参数和页面全局对象。
function readDesignPageSignals(maxCount) {
    const cssVariableNames = [];
    const visit = (rules) => {
        for (const rule of Array.from(rules)) {
            if (cssVariableNames.length >= maxCount)
                return;
            if (rule instanceof CSSStyleRule && /(^|,)\s*(:root|html)\s*(,|$)/u.test(rule.selectorText)) {
                for (const property of Array.from(rule.style)) {
                    if (cssVariableNames.length >= maxCount)
                        return;
                    if (property.startsWith("--") && !cssVariableNames.includes(property)) {
                        cssVariableNames.push(property);
                    }
                }
            }
            else if (rule instanceof CSSMediaRule || rule instanceof CSSSupportsRule) {
                visit(rule.cssRules);
            }
        }
    };
    for (const styleSheet of Array.from(document.styleSheets)) {
        try {
            visit(styleSheet.cssRules);
        }
        catch {
            // 跨域样式表不可读，跳过。
        }
    }
    const variants = [];
    for (const element of Array.from(document.body?.querySelectorAll("[data-variant]") ?? [])) {
        const value = element.getAttribute("data-variant")?.trim();
        if (value && !variants.includes(value))
            variants.push(value);
        if (variants.length >= maxCount)
            break;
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
      install: function () {
        return installDesignRuntime(
          { version: "22", bridgeKey: "__nibiDesign", maxCssVariables: 24 },
          createElementInspector({ maxTextChars: 4000, maxHtmlChars: 6000, maxAttributeChars: 500 }),
          readDesignPageSignals,
        );
      },
      signals: function () { return readDesignPageSignals(24); },
      command: function (command) {
        var runtime = window.__nibiDesignRuntime;
        return runtime ? runtime.run(command) : { ok: false, reason: "missing" };
      },
    }),
  });
})();
