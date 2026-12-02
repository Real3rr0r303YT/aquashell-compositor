/*
 * AquaShell Compositor website
 * Copyright (C) 2026 Real3rr0r303YT - licensed under the GNU GPL v3.0 or later.
 *
 * Progressive enhancement only: the page works fully without this file.
 * - Copy buttons for code blocks.
 * - Current year in the footer.
 */
(function () {
  "use strict";

  var year = document.getElementById("year");
  if (year) year.textContent = String(new Date().getFullYear());

  if (!navigator.clipboard || !window.isSecureContext) return;

  var blocks = document.querySelectorAll(".code-block");
  Array.prototype.forEach.call(blocks, function (block) {
    var code = block.querySelector("pre code");
    if (!code) return;

    var button = document.createElement("button");
    button.type = "button";
    button.className = "copy-button";
    button.textContent = "Copy";
    button.title = "Copy code to clipboard";
    button.setAttribute("aria-live", "polite");

    var timer = 0;
    button.addEventListener("click", function () {
      navigator.clipboard.writeText(code.textContent).then(
        function () { setState("Copied", "done"); },
        function () { setState("Copy failed", "error"); }
      );
    });

    function setState(label, state) {
      button.textContent = label;
      button.setAttribute("data-state", state);
      clearTimeout(timer);
      timer = setTimeout(function () {
        button.textContent = "Copy";
        button.removeAttribute("data-state");
      }, 1600);
    }

    block.appendChild(button);
  });
})();
