// Apply a saved theme before first paint. With nothing saved, the system setting decides.
document.documentElement.classList.add("js");
try {
  var t = localStorage.getItem("raspel-theme");
  if (t === "light" || t === "dark") document.documentElement.dataset.theme = t;
} catch (e) {}
