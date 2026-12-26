// What is drawn at a point of the page, for a note about it. Runs where the page cannot see it, and
// gives back text, as only that crosses over the same way everywhere.
(x, y) => {
  const HTML = 500;
  // Hit testing stops at the element that holds a shadow tree.
  const at = (root) => {
    const hit = root.elementFromPoint(x, y);
    return (hit && hit.shadowRoot && at(hit.shadowRoot)) || hit;
  };
  const element = at(document);
  if (!element || element === document.documentElement || element === document.body) return null;

  const tag = element.tagName.toLowerCase();
  const part = (node) => {
    if (node.id) return `#${CSS.escape(node.id)}`;
    const name = CSS.escape(node.tagName.toLowerCase());
    const alike = node.parentElement
      ? Array.from(node.parentElement.children).filter((it) => it.tagName === node.tagName)
      : [node];
    return alike.length > 1 ? `${name}:nth-of-type(${alike.indexOf(node) + 1})` : name;
  };
  const root = element.getRootNode();
  let selector = "";
  for (let node = element; node; node = node.parentElement) {
    selector = selector ? `${part(node)} > ${selector}` : part(node);
    if (root.querySelectorAll(selector).length === 1) break;
  }

  const names = [
    "display", "position", "width", "height", "margin", "padding", "gap", "color",
    "background-color", "font-family", "font-size", "font-weight", "line-height", "border",
    "border-radius", "opacity",
  ];
  const usual = new Set(["", "none", "normal", "auto", "static", "0px", "rgba(0, 0, 0, 0)"]);
  const computed = getComputedStyle(element);
  const styles = names
    .map((name) => [name, computed.getPropertyValue(name)])
    .filter(([name, value]) => !usual.has(value) && !(name === "opacity" && value === "1"))
    .filter(([name, value]) => !(name === "border" && value.startsWith("0px")))
    .map(([name, value]) => `${name}: ${value};`);

  const classes = Array.from(element.classList).slice(0, 2).map((name) => `.${name}`);
  const box = element.getBoundingClientRect();
  return JSON.stringify({
    tag,
    label: [tag, element.id && `#${element.id}`, ...classes].filter(Boolean).join(""),
    selector,
    // Half of a character that takes two would not be text any more.
    html: element.outerHTML.slice(0, HTML).replace(/[\ud800-\udbff]$/, ""),
    styles: styles.join("\n"),
    rect: [box.left, box.top, box.width, box.height],
  });
};
