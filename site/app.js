(() => {
  const BASE_INSTALL = 'curl -fsSL https://raw.githubusercontent.com/alexfdez1010/anycli/main/install.sh | bash';
  const AUTOLEARN_INSTALL = `${BASE_INSTALL} -s -- --with-autolearn`;

  const PANELS = {
    discovery: {
      tabId: 'tab-discovery',
      commands: [
        'anycli find "create linear issue" --compact',
        'anycli tools schema linear/create_issue --compact',
        `anycli call linear/create_issue --args '{"title":"Fix auth timeout","teamId":"ENG"}' --compact`,
      ].join('\n'),
      output: JSON.stringify(
        {
          ok: true,
          command: 'find',
          data: { hits: [{ ref: 'linear/create_issue', score: 4.82 }] },
        },
        null,
        2,
      ),
    },
    pipeline: {
      tabId: 'tab-pipeline',
      commands:
        `anycli call github/list_issues --args '{"state":"open"}' --compact \\\n  | jq '.data.items[0]' \\\n  | anycli call linear/create_issue --stdin --compact`,
      output: JSON.stringify(
        {
          ok: true,
          command: 'call',
          data: { ref: 'linear/create_issue', status: 'created', coldStartMs: 3.1 },
        },
        null,
        2,
      ),
    },
    skills: {
      tabId: 'tab-skills',
      commands: [
        'anycli skills search "oauth mcp" --compact',
        'anycli skills read anycli-mcp --compact',
        'anycli skills resource anycli-mcp references/commands.md --compact',
        'anycli skills sync',
      ].join('\n'),
      output: JSON.stringify(
        {
          ok: true,
          command: 'skills.search',
          data: { hits: [{ name: 'anycli-mcp', score: 5.41, tier: 1 }] },
        },
        null,
        2,
      ),
    },
    oauth: {
      tabId: 'tab-oauth',
      commands: [
        'anycli mcp add linear --transport http --url https://mcp.linear.app/mcp --auth oauth',
        'anycli mcp login linear',
        'anycli mcp list --compact',
      ].join('\n'),
      output: JSON.stringify(
        {
          ok: true,
          command: 'mcp.list',
          data: {
            servers: [{ name: 'linear', transport: 'http', hasToken: true, redacted: true }],
          },
        },
        null,
        2,
      ),
    },
  };

  const heroCmd = document.getElementById('heroInstallCmd');
  const autolearnToggle = document.getElementById('autolearnToggle');
  const copyStatus = document.getElementById('copyStatus');
  const video = document.getElementById('launchVideo');
  const chapterBtns = Array.from(document.querySelectorAll('.chapter-btn'));
  const tabBtns = Array.from(document.querySelectorAll('.tab-btn'));
  const termPanel = document.getElementById('panel-terminal');
  const termCommands = document.getElementById('termCommands');
  const termOutput = document.getElementById('termOutput');
  const copyTerminalBtn = document.getElementById('copyTerminalBtn');

  async function copyText(text, btn) {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const area = document.createElement('textarea');
      area.value = text;
      area.setAttribute('readonly', '');
      area.style.position = 'fixed';
      area.style.opacity = '0';
      document.body.appendChild(area);
      area.select();
      document.execCommand('copy');
      area.remove();
    }

    const prev = btn.textContent;
    btn.textContent = 'Copied';
    btn.classList.add('is-copied');
    if (copyStatus) copyStatus.textContent = 'Copied to clipboard';

    window.setTimeout(() => {
      btn.textContent = prev;
      btn.classList.remove('is-copied');
      if (copyStatus) copyStatus.textContent = '';
    }, 1600);
  }

  if (autolearnToggle && heroCmd) {
    autolearnToggle.addEventListener('change', () => {
      heroCmd.textContent = autolearnToggle.checked ? AUTOLEARN_INSTALL : BASE_INSTALL;
    });
  }

  document.querySelectorAll('[data-copy-target]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const target = document.getElementById(btn.dataset.copyTarget);
      if (target) copyText(target.textContent.trim(), btn);
    });
  });

  if (copyTerminalBtn && termCommands) {
    copyTerminalBtn.addEventListener('click', () => {
      copyText(termCommands.textContent.trim(), copyTerminalBtn);
    });
  }

  function setActiveChapter(activeBtn) {
    chapterBtns.forEach((btn) => {
      const on = btn === activeBtn;
      btn.classList.toggle('is-active', on);
      btn.setAttribute('aria-pressed', String(on));
    });
  }

  chapterBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const t = Number(btn.dataset.time || 0);
      setActiveChapter(btn);
      if (!video) return;
      const seekAndPlay = () => {
        try {
          video.currentTime = t;
        } catch {}
        const p = video.play();
        if (p && typeof p.catch === 'function') p.catch(() => {});
      };
      if (video.readyState >= 1) {
        seekAndPlay();
      } else {
        video.addEventListener('loadedmetadata', seekAndPlay, { once: true });
        video.load();
      }
    });
  });

  if (video && chapterBtns.length) {
    video.addEventListener('timeupdate', () => {
      const now = video.currentTime;
      let match = chapterBtns[0];
      for (const btn of chapterBtns) {
        if (now + 0.15 >= Number(btn.dataset.time || 0)) match = btn;
      }
      setActiveChapter(match);
    });
  }

  tabBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const data = PANELS[btn.dataset.panel];
      if (!data) return;
      tabBtns.forEach((tab) => {
        const on = tab === btn;
        tab.classList.toggle('is-active', on);
        tab.setAttribute('aria-selected', String(on));
      });
      if (termPanel) termPanel.setAttribute('aria-labelledby', data.tabId);
      if (termCommands) termCommands.textContent = data.commands;
      if (termOutput) termOutput.textContent = data.output;
    });
  });
})();
