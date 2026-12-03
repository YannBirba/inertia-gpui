// A link back to the site's landing page, above the table of contents.
(function () {
  var box = document.querySelector(".sidebar .sidebar-scrollbox");
  if (!box || box.querySelector(".inertia-home")) return;
  var root = (typeof path_to_root === "string" ? path_to_root : "") + "../";
  var link = document.createElement("a");
  link.className = "inertia-home";
  link.href = root;
  link.innerHTML =
    '<span class="mark"><svg width="18" height="18" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 16 10 4l5 12"/></svg></span>inertia-gpui';
  box.insertBefore(link, box.firstChild);
})();
