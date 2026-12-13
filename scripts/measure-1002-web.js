(async () => {
  const frames = [];
  const diffMs = [];
  const switchMs = [];
  const toolMs = [];
  const approvalMs = [];
  const nextFrame = () => new Promise((resolve) => requestAnimationFrame(resolve));
  const buttons = () => Array.from(document.querySelectorAll('button'));
  const waitFor = async (test) => {
    const start = performance.now();
    while (!test()) {
      if (performance.now() - start > 2500) throw new Error(`Timed out: ${test}`);
      await nextFrame();
    }
  };
  const scheduled = new Set();
  const attention = document.querySelector('[data-attention]');
  const observer = new MutationObserver(() => {
    for (const match of attention.textContent.matchAll(/PERF-APPROVAL-(\d+)/g)) {
      const sent = Number(match[1]);
      if (!scheduled.has(sent)) {
        scheduled.add(sent);
        approvalMs.push(Date.now() - sent);
      }
    }
  });
  const deadline = performance.now() + 12000;
  const sample = (time) => {
    frames.push(time);
    if (window.velaDesktop) {
      const scroller = document.querySelector('main section .overflow-y-auto.scrollbar-thin');
      if (scroller) scroller.scrollTop = scroller.scrollHeight - scroller.clientHeight - Math.round(120 * (1 + Math.sin(time / 250)));
    }
    if (performance.now() < deadline) requestAnimationFrame(sample);
  };
  requestAnimationFrame(sample);
  for (let round = 0; round < 12; round++) {
    const large = round % 2 === 1;
    const path = large ? 'large.txt' : 'small.txt';
    const marker = large ? '标记行 0' : 'small-diff-marker';
    await waitFor(() => buttons().some((item) => item.title === path));
    const start = performance.now();
    buttons().find((item) => item.title === path).click();
    await waitFor(() => buttons().some((item) => item.textContent.includes(marker)));
    diffMs.push(performance.now() - start);
    if (round === 3 || round === 7) {
      const title = `Perf task ${round === 3 ? 1 : 3}`;
      const task = buttons().find((item) => item.textContent.includes(title));
      const before = performance.now();
      task.click();
      await waitFor(() => document.querySelector('main section header').textContent.includes(title));
      switchMs.push(performance.now() - before);
      await waitFor(() => buttons().some((item) => item.textContent.includes('标记行 0')));
    }
    if (round % 3 === 1) {
      await waitFor(() => buttons().some((item) => item.textContent.includes('Perf tool')));
      const tool = buttons().filter((item) => item.textContent.includes('Perf tool')).at(-1);
      const before = performance.now();
      tool.click();
      await waitFor(() => tool.parentElement.textContent.includes('expanded tool marker'));
      toolMs.push(performance.now() - before);
    }
    await new Promise((resolve) => setTimeout(resolve, 350));
  }
  observer.observe(attention, { subtree: true, childList: true, characterData: true });
  while (performance.now() < deadline) await nextFrame();
  observer.disconnect();
  const gaps = frames.slice(1).map((time, index) => time - frames[index]).sort((left, right) => left - right);
  return { fps: (frames.length - 1) * 1000 / (frames.at(-1) - frames[0]), p95FrameMs: gaps[Math.floor(gaps.length * 0.95)],
    maxFrameMs: gaps.at(-1), diffMs, switchMs, toolMs, approvalMs };
})()
