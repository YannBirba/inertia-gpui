// A link back to the site's landing page, above the table of contents.
(function () {
  var box = document.querySelector(".sidebar .sidebar-scrollbox");
  if (!box || box.querySelector(".inertia-home")) return;
  var root = (typeof path_to_root === "string" ? path_to_root : "") + "../";
  var link = document.createElement("a");
  link.className = "inertia-home";
  link.href = root;
  link.innerHTML =
    '<span class="mark"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="#fff" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M3 13 8 3l5 10"/></svg></span>inertia-gpui';
  box.insertBefore(link, box.firstChild);
})();
