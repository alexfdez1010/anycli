(() => {
  const BASE_INSTALL = 'curl -fsSL https://alexfdez1010.github.io/anycli/install.sh | bash';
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
          data: { ref: 'linear/create_issue', status: 'created' },
        },
        null,
        2,
      ),
    },
    autolearn: {
      tabId: 'tab-autolearn',
      commands: [
        'anycli skills search "triage linear pr" --compact',
        'anycli skills validate /tmp/triage-pr --compact',
        'anycli skills add /tmp/triage-pr --compact',
      ].join('\n'),
      output: JSON.stringify(
        {
          ok: true,
          command: 'skills validate',
          data: {
            valid: true,
            skillDir: '/tmp/triage-pr',
            name: 'triage-pr',
            lineCount: 42,
            errors: [],
            warnings: [],
          },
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
          command: 'mcp list',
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
  const tabBtns = Array.from(document.querySelectorAll('.tab-btn'));
  const termPanel = document.getElementById('panel-terminal');
  const termCommands = document.getElementById('termCommands');
  const termOutput = document.getElementById('termOutput');
  const copyTerminalBtn = document.getElementById('copyTerminalBtn');

  let activeCommands = PANELS.discovery.commands;

  function formatPromptCommands(commands) {
    return commands
      .split('\n')
      .map((line) => (line.startsWith('  ') ? line : `$ ${line}`))
      .join('\n');
  }

  function syncAutolearnState(checked) {
    if (heroCmd) {
      heroCmd.textContent = checked ? AUTOLEARN_INSTALL : BASE_INSTALL;
    }
  }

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

  if (autolearnToggle) {
    syncAutolearnState(autolearnToggle.checked);
    autolearnToggle.addEventListener('change', () => {
      syncAutolearnState(autolearnToggle.checked);
      if (copyStatus) {
        copyStatus.textContent = autolearnToggle.checked
          ? 'Updated install command with --with-autolearn'
          : 'Reverted to core install command';
        window.setTimeout(() => {
          copyStatus.textContent = '';
        }, 2000);
      }
    });
  }

  document.querySelectorAll('[data-copy-target]').forEach((btn) => {
    btn.addEventListener('click', () => {
      const target = document.getElementById(btn.dataset.copyTarget);
      if (target) copyText(target.textContent.trim(), btn);
    });
  });

  if (copyTerminalBtn) {
    copyTerminalBtn.addEventListener('click', () => {
      copyText(activeCommands, copyTerminalBtn);
    });
  }

  tabBtns.forEach((btn) => {
    btn.addEventListener('click', () => {
      const data = PANELS[btn.dataset.panel];
      if (!data) return;
      activeCommands = data.commands;
      tabBtns.forEach((tab) => {
        const on = tab === btn;
        tab.classList.toggle('is-active', on);
        tab.setAttribute('aria-selected', String(on));
      });
      if (termPanel) termPanel.setAttribute('aria-labelledby', data.tabId);
      if (termCommands) termCommands.textContent = formatPromptCommands(data.commands);
      if (termOutput) termOutput.textContent = data.output;
    });
  });
})();
