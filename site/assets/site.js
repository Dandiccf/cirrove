(() => {
  document.querySelectorAll('[role="tablist"]').forEach((tablist) => {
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
  });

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

  const lightbox = document.getElementById("screenshot-lightbox");
  if (lightbox && typeof lightbox.showModal === "function") {
    const lightboxImg = lightbox.querySelector("img");
    const lightboxCaption = lightbox.querySelector("[data-lightbox-caption]");
    const closeBtn = lightbox.querySelector("[data-lightbox-close]");

    document.querySelectorAll("[data-lightbox]").forEach((trigger) => {
      trigger.addEventListener("click", () => {
        const img = trigger.querySelector("img");
        if (!img || !lightboxImg) return;
        lightboxImg.src = img.currentSrc || img.src;
        lightboxImg.alt = img.alt;
        if (lightboxCaption) {
          lightboxCaption.textContent = trigger.getAttribute("data-caption") || img.alt;
        }
        lightbox.showModal();
      });
    });

    if (closeBtn) {
      closeBtn.addEventListener("click", () => lightbox.close());
    }
    lightbox.addEventListener("click", (event) => {
      if (event.target === lightbox) {
        lightbox.close();
      }
    });
  }

  const filterButtons = [...document.querySelectorAll("[data-plugin-filter]")];
  if (filterButtons.length > 0) {
    const cards = [...document.querySelectorAll("[data-plugin-kind]")];
    filterButtons.forEach((btn) => {
      btn.addEventListener("click", () => {
        const target = btn.getAttribute("data-plugin-filter");
        filterButtons.forEach((b) => {
          const active = b === btn;
          b.classList.toggle("active", active);
          b.setAttribute("aria-pressed", active ? "true" : "false");
        });
        cards.forEach((card) => {
          card.hidden = target !== "all" && card.getAttribute("data-plugin-kind") !== target;
        });
      });
    });
  }
})();
