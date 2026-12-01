/*
  AquaShell Compositor website
  Copyright (C) 2026 Real3rr0r303YT - licensed under the GNU GPL v3.0 or later.
*/
(function () {
  "use strict";

  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => Array.from(root.querySelectorAll(sel));
  const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;

  // ---------- Theme toggle ----------
  const root = document.documentElement;
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const currentTheme = () => root.dataset.theme || (media.matches ? "dark" : "light");
  $("#theme-toggle").addEventListener("click", () => {
    const next = currentTheme() === "dark" ? "light" : "dark";
    root.dataset.theme = next;
    try { localStorage.setItem("aquashell-theme", next); } catch (e) { /* private mode */ }
  });

  // ---------- Copy buttons ----------
  $$(".copy").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const text = btn.parentElement.querySelector("code").innerText;
      try {
        await navigator.clipboard.writeText(text);
        btn.textContent = "Copied";
      } catch (e) {
        btn.textContent = "Press Ctrl+C";
      }
      setTimeout(() => (btn.textContent = "Copy"), 1600);
    });
  });

  // ---------- Mockup: clock ----------
  const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
  const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  const pad = (n) => String(n).padStart(2, "0");
  const clock = $("#m-clock");
  const tick = () => {
    const d = new Date();
    clock.textContent = `${DAYS[d.getDay()]} ${pad(d.getDate())} ${MONTHS[d.getMonth()]}  ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  };
  tick();
  setInterval(tick, 10000);

  // ---------- Mockup: toast ----------
  const toast = $("#m-toast");
  let toastTimer;
  const showToast = (msg) => {
    toast.textContent = msg;
    toast.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => (toast.hidden = true), 2200);
  };

  // ---------- Mockup: AquaShell menu ----------
  const menuBtn = $("#m-menu-btn");
  const dropdown = $("#m-dropdown");
  const setMenu = (open) => {
    dropdown.hidden = !open;
    menuBtn.setAttribute("aria-expanded", String(open));
  };
  menuBtn.addEventListener("click", (e) => {
    e.stopPropagation();
    setMenu(dropdown.hidden);
  });
  document.addEventListener("click", (e) => {
    if (!dropdown.hidden && !dropdown.contains(e.target)) setMenu(false);
  });
  $$("[data-toast]", dropdown).forEach((b) =>
    b.addEventListener("click", () => {
      setMenu(false);
      showToast(b.dataset.toast);
    })
  );
  const dock = $("#m-dock");
  const toggleDockBtn = $("#m-toggle-dock");
  toggleDockBtn.addEventListener("click", () => {
    const hidden = dock.classList.toggle("hidden");
    toggleDockBtn.textContent = hidden ? "Show Dock" : "Hide Dock";
    setMenu(false);
  });

  // ---------- Mockup: window snapping ----------
  const win = $("#m-window");
  $$("[data-snap]").forEach((b) =>
    b.addEventListener("click", () => {
      win.dataset.layout = b.dataset.snap;
    })
  );

  // ---------- Mockup: dock magnification ----------
  const icons = $$(".m-icon", dock);
  const MAG = 1.6;
  const RANGE = 2.6; // in icon widths
  let raf = 0;
  let mouseX = null;
  const applyMagnification = () => {
    raf = 0;
    icons.forEach((icon) => {
      let scale = 1;
      if (mouseX !== null && !reducedMotion) {
        const r = icon.getBoundingClientRect();
        const base = parseFloat(getComputedStyle(icon).getPropertyValue("--size")) || 46;
        const center = r.left + r.width / 2;
        const d = Math.min(Math.abs(mouseX - center) / (base * RANGE), 1);
        scale = 1 + (MAG - 1) * ((1 + Math.cos(Math.PI * d)) / 2);
      }
      icon.style.setProperty("--scale", scale.toFixed(3));
    });
  };
  dock.addEventListener("mousemove", (e) => {
    mouseX = e.clientX;
    if (!raf) raf = requestAnimationFrame(applyMagnification);
  });
  dock.addEventListener("mouseleave", () => {
    mouseX = null;
    if (!raf) raf = requestAnimationFrame(applyMagnification);
  });

  // ---------- Mockup: activating apps ----------
  const appLabel = $("#m-app");
  const titleLabel = $("#m-title");
  const winTitle = $("#m-win-title");
  const activate = (icon) => {
    appLabel.textContent = icon.dataset.app;
    titleLabel.textContent = icon.dataset.title;
    winTitle.textContent = icon.dataset.title;
    const dot = icon.querySelector(".dot");
    if (!dot.classList.contains("on")) {
      icon.classList.remove("bounce");
      void icon.offsetWidth; // restart animation
      icon.classList.add("bounce");
      dot.classList.add("on");
    }
  };
  icons.forEach((icon) => icon.addEventListener("click", () => activate(icon)));

  // ---------- Mockup: launcher ----------
  const launcher = $("#m-launcher");
  const search = $("#m-search");
  const results = $("#m-results");
  const ENTRIES = [
    { name: "Files", kind: "Application" },
    { name: "Terminal", kind: "Application" },
    { name: "Browser", kind: "Application" },
    { name: "Notes", kind: "Application" },
    { name: "Settings", kind: "Application" },
    { name: "AquaShell: Reload Configuration", kind: "Command" },
    { name: "AquaShell: Toggle Dock", kind: "Command" },
    { name: "AquaShell: Support on Buy Me a Coffee", kind: "Command" },
  ];
  let selected = 0;
  let current = [];
  const score = (name, q) => {
    const n = name.toLowerCase();
    if (!q) return 0;
    if (n.startsWith(q)) return 1000 - n.length;
    if (n.split(/[^a-z0-9]+/).some((w) => w.startsWith(q))) return 800 - n.length;
    if (n.includes(q)) return 600 - n.length;
    let i = 0;
    for (const c of n) if (c === q[i]) i++;
    return i === q.length ? 300 - n.length : -1;
  };
  const render = () => {
    const q = search.value.trim().toLowerCase();
    current = ENTRIES.map((e) => ({ e, s: score(e.name, q) }))
      .filter((x) => x.s >= 0)
      .sort((a, b) => b.s - a.s)
      .slice(0, 5)
      .map((x) => x.e);
    selected = Math.min(selected, Math.max(current.length - 1, 0));
    results.innerHTML = "";
    current.forEach((e, i) => {
      const li = document.createElement("li");
      li.setAttribute("role", "option");
      li.className = i === selected ? "sel" : "";
      const name = document.createElement("span");
      name.textContent = e.name;
      const kind = document.createElement("small");
      kind.textContent = e.kind;
      li.append(name, kind);
      li.addEventListener("mousedown", (ev) => {
        ev.preventDefault();
        selected = i;
        run();
      });
      results.appendChild(li);
    });
  };
  const openLauncher = () => {
    launcher.hidden = false;
    search.value = "";
    selected = 0;
    render();
    search.focus({ preventScroll: true });
  };
  const closeLauncher = () => (launcher.hidden = true);
  const run = () => {
    const e = current[selected];
    closeLauncher();
    if (!e) return;
    if (e.kind === "Application") {
      const icon = icons.find((i) => i.dataset.app === e.name);
      if (icon) activate(icon);
    } else if (e.name.includes("Toggle Dock")) {
      toggleDockBtn.click();
    } else if (e.name.includes("Coffee")) {
      window.open("https://buymeacoffee.com/3rr0r303YT", "_blank", "noopener");
    } else {
      showToast("Configuration reloaded");
    }
  };
  $$("[data-open-launcher]").forEach((b) =>
    b.addEventListener("click", () => {
      setMenu(false);
      openLauncher();
    })
  );
  search.addEventListener("input", () => {
    selected = 0;
    render();
  });
  search.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { selected = (selected + 1) % Math.max(current.length, 1); render(); e.preventDefault(); }
    else if (e.key === "ArrowUp") { selected = (selected - 1 + current.length) % Math.max(current.length, 1); render(); e.preventDefault(); }
    else if (e.key === "Enter") { run(); e.preventDefault(); }
    else if (e.key === "Escape") { closeLauncher(); }
  });
  search.addEventListener("blur", () => setTimeout(closeLauncher, 120));

  // Alt+Space opens the demo launcher while the mockup is on screen.
  const mockup = $("#mockup");
  document.addEventListener("keydown", (e) => {
    if (e.altKey && e.code === "Space") {
      const r = mockup.getBoundingClientRect();
      if (r.bottom > 0 && r.top < window.innerHeight) {
        e.preventDefault();
        launcher.hidden ? openLauncher() : closeLauncher();
      }
    }
  });
})();
