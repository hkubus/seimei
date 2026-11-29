// Maths in replies, typeset by KaTeX (vendored in katex/), fetched the first time a reply holds some.
// md() leaves each formula as its source in a .tex element; one KaTeX can't read keeps showing its source.

let katex = null;

function load() {
  katex ??= new Promise((ok, fail) => {
    const css = document.createElement('link');
    css.rel = 'stylesheet';
    css.href = new URL('./katex/katex.min.css', import.meta.url);
    const js = document.createElement('script');
    js.src = new URL('./katex/katex.min.js', import.meta.url);
    js.onload = () => ok(window.katex);
    js.onerror = () => {
      katex = null;
      fail(new Error('KaTeX did not load'));
    };
    document.head.append(css, js);
  });
  return katex;
}

// katex.render builds DOM nodes and sets their styles one by one, which the page's CSP allows; its HTML string form would not be.
export function drawMaths(root) {
  const todo = [...root.querySelectorAll('.tex:not(.drawn, .bad)')];
  if (!todo.length) return;
  load().then((k) => {
    for (const n of todo) {
      try {
        k.render(n.textContent, n, { displayMode: n.tagName === 'DIV', throwOnError: true, strict: 'ignore' });
        n.classList.add('drawn');
      } catch {
        n.classList.add('bad');
      }
    }
  }, () => {});
}
