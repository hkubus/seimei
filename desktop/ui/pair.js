// The pairing page. The window also shows the server's own page, which gets no IPC: only this local page may invoke.
const invoke = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);

async function refresh() {
  const s = await invoke('status');
  const b = s.brand || 'meimei';
  document.title = b;
  const heading = document.querySelector('h1');
  if (heading) heading.textContent = b;
  $('note').textContent = s.note;
  $('note').hidden = !s.note;
  $('form').hidden = s.paired;
  $('paired').hidden = !s.paired;
  if (s.paired) {
    $('paired').textContent = `Paired with ${s.server} as ${s.name}. Its page opens once the server answers.`;
  } else if (!$('name').value) {
    $('name').value = s.name;
  }
}

$('form').addEventListener('submit', async (e) => {
  e.preventDefault();
  $('error').hidden = true;
  $('pair').disabled = true;
  try {
    await invoke('pair', { server: $('server').value, code: $('code').value, name: $('name').value });
    await refresh();
  } catch (err) {
    $('error').textContent = String(err);
    $('error').hidden = false;
  } finally {
    $('pair').disabled = false;
  }
});

refresh();
setInterval(() => {
  if (!$('paired').hidden) refresh();
}, 2000);
