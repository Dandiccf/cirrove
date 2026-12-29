(() => {
  const tablist = document.querySelector('[role="tablist"]');
  if (tablist) {
    const tabs = [...tablist.querySelectorAll('[role="tab"]')];
    const panels = tabs.map((tab) => document.getElementById(tab.getAttribute("aria-controls")));

    const activate = (nextTab, focus = false) => {
      tabs.forEach((tab, idx) => {
        const selected = tab === nextTab;
        tab.setAttribute("aria-selected", selected ? "true" : "false");
        tab.tabIndex = selected ? 0 : -1;
        if (panels[idx]) {
          panels[idx].hidden = !selected;
        }
      });
      if (focus) {
        nextTab.focus();
      }
    };

    tabs.forEach((tab, index) => {
      tab.addEventListener("click", () => activate(tab, false));
      tab.addEventListener("keydown", (event) => {
        if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
          event.preventDefault();
          const delta = event.key === "ArrowRight" ? 1 : -1;
          const next = tabs[(index + delta + tabs.length) % tabs.length];
          activate(next, true);
        } else if (event.key === "Home") {
          event.preventDefault();
          activate(tabs[0], true);
        } else if (event.key === "End") {
          event.preventDefault();
          activate(tabs[tabs.length - 1], true);
        }
      });
    });
  }

  document.querySelectorAll("[data-copy]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const wrap = btn.closest(".code-wrap");
      const code = wrap ? wrap.querySelector("code") : null;
      if (!code || !navigator.clipboard) return;
      const original = btn.textContent;
      try {
        await navigator.clipboard.writeText(code.innerText.trim());
        btn.textContent = "Copied!";
      } catch {
        btn.textContent = "Press Ctrl+C";
      }
      window.setTimeout(() => {
        btn.textContent = original;
      }, 1600);
    });
  });
})();
