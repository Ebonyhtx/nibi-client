// W2-08: 内置浏览器页面桥。只转发本地预览页里的设计事件 / 撤销快捷键；
// 宿主仍会逐字段校验、截断和校验来源，不信任页面脚本。
(function () {
  var SIGNED_PREVIEW_HOST_RE = /^[a-f0-9]{64}$/u;
  var MAX_DESIGN_MESSAGE_BYTES = 256 * 1024;

  function isLocalPreviewUrl(raw) {
    try {
      var url = new URL(raw || "");
      if (url.protocol === "file:") return url.host === "" && !url.port;
      // wry 在 Windows 上把 nibi-html://<sig>/... 映射成 http://nibi-html.<sig>/...
      if (url.protocol === "http:" || url.protocol === "https:") {
        if (url.hostname.indexOf("nibi-html.") !== 0) return false;
        var mappedHost = url.hostname.slice("nibi-html.".length);
        if (!SIGNED_PREVIEW_HOST_RE.test(mappedHost)) return false;
        var mappedParts = url.pathname.split("/");
        return Boolean(mappedParts[1]) && mappedParts.length > 2;
      }
      if (url.protocol !== "nibi-html:") return false;
      if (url.port || url.username || url.password) return false;
      if (!SIGNED_PREVIEW_HOST_RE.test(url.hostname)) return false;
      var parts = url.pathname.split("/");
      var encodedRoot = parts[1];
      var segments = parts.slice(2);
      return Boolean(encodedRoot) && segments.length > 0;
    } catch (_error) {
      return false;
    }
  }

  function forward(channel, payload) {
    try {
      if (!window.ipc || typeof window.ipc.postMessage !== "function") return;
      window.ipc.postMessage(
        JSON.stringify({ __nibiBridge: 1, channel: channel, payload: payload }),
      );
    } catch (_error) {
      // 宿主不可用时不吞掉页面行为。
    }
  }

  function isEditableKeyTarget(event) {
    var path = typeof event.composedPath === "function" ? event.composedPath() : [];
    for (var index = 0; index < path.length; index += 1) {
      var node = path[index];
      if (!node || node.nodeType !== 1) continue;
      if (node.isContentEditable) return true;
      var tag = String(node.tagName || "").toUpperCase();
      if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
    }
    return false;
  }

  window.addEventListener(
    "message",
    function (event) {
      if (event.source !== window) return;
      if (!isLocalPreviewUrl(window.location && window.location.href)) return;
      var data = event.data;
      if (!data || typeof data !== "object" || data.__nibiDesign !== 1) return;
      if (!Array.isArray(data.events) || data.events.length === 0) return;
      var bytes;
      try {
        bytes = new TextEncoder().encode(JSON.stringify(data.events)).byteLength;
      } catch (_error) {
        return;
      }
      if (bytes > MAX_DESIGN_MESSAGE_BYTES) return;
      forward("design-events", data.events);
    },
    false,
  );

  window.addEventListener(
    "keydown",
    function (event) {
      if (!isLocalPreviewUrl(window.location && window.location.href)) return;
      if (!event.isTrusted || event.repeat || event.altKey) return;
      if (!(event.metaKey || event.ctrlKey) || String(event.key || "").toLowerCase() !== "z") {
        return;
      }
      if (isEditableKeyTarget(event)) return;
      forward("design-undo-shortcut", { redo: Boolean(event.shiftKey) });
    },
    true,
  );
})();
