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
// maxSize caps \rule and every other size, in em; style.css clips each formula to its own box, so none can draw over the page.
export function drawMaths(root) {
  const todo = [...root.querySelectorAll('.tex:not(.drawn, .bad)')];
  if (!todo.length) return;
  load().then((k) => {
    for (const n of todo) {
      // A drawn formula keeps its source, so a reply still streaming can keep it while the text around it grows.
      n.dataset.src = n.textContent;
      try {
        k.render(n.dataset.src, n, { displayMode: n.tagName === 'DIV', throwOnError: true, strict: 'ignore', maxSize: 5, maxExpand: 500 });
        n.classList.add('drawn');
      } catch {
        n.classList.add('bad');
      }
    }
  }, () => {});
}
