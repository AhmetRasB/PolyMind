// POLYMIND: a small DOM for tests that mount real Solid components. No DOM package is a dependency of this UI, so
// this covers what the Solid runtime and the chat components touch: a node tree, HTML parsing (parse5), simple CSS
// selectors and events with capture and bubble phases. There is no layout: sizes are fixed numbers.
import { parseFragment, type DefaultTreeAdapterTypes } from "parse5";

const HTML_NS = "http://www.w3.org/1999/xhtml";
type Listener = { type: string; run: (event: Event) => void; raw: unknown; capture: boolean; once: boolean };

class MiniTarget {
  private listeners: Listener[] = [];
  addEventListener(type: string, listener: unknown, options?: boolean | AddEventListenerOptions) {
    const capture = typeof options === "boolean" ? options : options?.capture === true;
    if (!listener || this.listeners.some((l) => l.type === type && l.raw === listener && l.capture === capture)) {
      return;
    }
    const run =
      typeof listener === "function"
        ? (event: Event) => void listener.call(this, event)
        : (event: Event) => (listener as EventListenerObject).handleEvent(event);
    this.listeners.push({ type, run, raw: listener, capture, once: typeof options === "object" && options.once === true });
    const signal = typeof options === "object" ? options.signal : undefined;
    signal?.addEventListener("abort", () => this.removeEventListener(type, listener, capture));
  }
  removeEventListener(type: string, listener: unknown, options?: boolean | EventListenerOptions) {
    const capture = typeof options === "boolean" ? options : options?.capture === true;
    this.listeners = this.listeners.filter((l) => l.type !== type || l.raw !== listener || l.capture !== capture);
  }
  fire(event: MiniEvent, capture: boolean) {
    for (const l of [...this.listeners]) {
      if (l.type !== event.type || l.capture !== capture || event.stoppedNow) {
        continue;
      }
      if (l.once) {
        this.listeners = this.listeners.filter((other) => other !== l);
      }
      event.currentTarget = this;
      l.run(event as unknown as Event);
    }
  }
  dispatchEvent(event: MiniEvent): boolean {
    event.target ??= this;
    const path: MiniTarget[] = [];
    for (let node: MiniTarget | null = this; node; node = node instanceof MiniNode ? node.parentNode : null) {
      path.push(node);
    }
    if (path.at(-1) === miniDocument) {
      path.push(miniWindow);
    }
    event.path = path;
    for (const node of path.toReversed()) {
      if (!event.stopped) {
        node.fire(event, true);
      }
    }
    for (const node of event.bubbles ? path : path.slice(0, 1)) {
      if (!event.stopped) {
        node.fire(event, false);
      }
    }
    event.currentTarget = null;
    return !event.defaultPrevented;
  }
}

class MiniEvent {
  target: unknown = null;
  currentTarget: unknown = null;
  path: MiniTarget[] = [];
  defaultPrevented = false;
  stopped = false;
  stoppedNow = false;
  bubbles: boolean;
  [key: string]: unknown;
  constructor(
    readonly type: string,
    init: Record<string, unknown> = {},
  ) {
    this.bubbles = init.bubbles === true;
    for (const [key, value] of Object.entries(init)) {
      this[key] = value;
    }
  }
  preventDefault() {
    this.defaultPrevented = true;
  }
  stopPropagation() {
    this.stopped = true;
  }
  stopImmediatePropagation() {
    this.stopped = true;
    this.stoppedNow = true;
  }
  composedPath() {
    return this.path;
  }
}

class MiniKeyboardEvent extends MiniEvent {
  constructor(type: string, init: Record<string, unknown> = {}) {
    super(type, {
      isComposing: false,
      keyCode: 0,
      altKey: false,
      ctrlKey: false,
      metaKey: false,
      shiftKey: false,
      repeat: false,
      ...init,
    });
  }
  getModifierState() {
    return false;
  }
}

class MiniNode extends MiniTarget {
  parentNode: MiniNode | null = null;
  childNodes: MiniNode[] = [];
  constructor(readonly nodeType: number, readonly nodeName: string) {
    super();
  }
  get ownerDocument() {
    return miniDocument;
  }
  get parentElement(): MiniElement | null {
    return this.parentNode instanceof MiniElement ? this.parentNode : null;
  }
  get firstChild(): MiniNode | null {
    return this.childNodes[0] ?? null;
  }
  get lastChild(): MiniNode | null {
    return this.childNodes.at(-1) ?? null;
  }
  private sibling(step: number): MiniNode | null {
    const list = this.parentNode?.childNodes;
    return list?.[list.indexOf(this) + step] ?? null;
  }
  get nextSibling() {
    return this.sibling(1);
  }
  get previousSibling(): any {
    const index = this.parentNode?.childNodes.indexOf(this) ?? 0;
    return index > 0 ? this.sibling(-1) : null;
  }
  get isConnected(): boolean {
    let node: MiniNode | null = this;
    while (node?.parentNode) {
      node = node.parentNode;
    }
    return node === miniDocument;
  }
  getRootNode() {
    let node: MiniNode = this;
    while (node.parentNode) {
      node = node.parentNode;
    }
    return node;
  }
  contains(other: MiniNode | null) {
    for (let node = other; node; node = node.parentNode) {
      if (node === this) {
        return true;
      }
    }
    return false;
  }
  insertBefore<T extends MiniNode>(node: T, before: MiniNode | null): T {
    if (node.nodeType === 11) {
      for (const child of [...node.childNodes]) {
        this.insertBefore(child, before);
      }
      return node;
    }
    node.remove();
    const index = before ? this.childNodes.indexOf(before) : this.childNodes.length;
    if (index < 0) {
      throw new Error("insertBefore: the reference node is not a child");
    }
    this.childNodes.splice(index, 0, node);
    node.parentNode = this;
    return node;
  }
  appendChild<T extends MiniNode>(node: T): T {
    return this.insertBefore(node, null);
  }
  append(...nodes: (MiniNode | string)[]) {
    for (const node of nodes) {
      this.appendChild(typeof node === "string" ? new MiniText(node) : node);
    }
  }
  removeChild<T extends MiniNode>(node: T): T {
    const index = this.childNodes.indexOf(node);
    if (index < 0) {
      throw new Error("removeChild: not a child");
    }
    this.childNodes.splice(index, 1);
    node.parentNode = null;
    return node;
  }
  replaceChild<T extends MiniNode>(node: MiniNode, old: T): T {
    this.insertBefore(node, old);
    return this.removeChild(old);
  }
  replaceChildren(...nodes: MiniNode[]) {
    for (const child of [...this.childNodes]) {
      child.remove();
    }
    this.append(...nodes);
  }
  remove() {
    this.parentNode?.removeChild(this);
  }
  before(...nodes: MiniNode[]) {
    for (const node of nodes) {
      this.parentNode?.insertBefore(node, this);
    }
  }
  after(...nodes: MiniNode[]) {
    const next = this.nextSibling;
    for (const node of nodes) {
      this.parentNode?.insertBefore(node, next);
    }
  }
  replaceWith(...nodes: MiniNode[]) {
    this.before(...nodes);
    this.remove();
  }
  get textContent(): string {
    return this.childNodes.map((child) => (child.nodeType === 8 ? "" : child.textContent)).join("");
  }
  set textContent(value: string) {
    this.replaceChildren(...(value ? [new MiniText(value)] : []));
  }
  cloneNode(deep = false): MiniNode {
    const copy = this.shallowClone();
    if (deep) {
      for (const child of this.childNodes) {
        copy.appendChild(child.cloneNode(true));
      }
    }
    return copy;
  }
  protected shallowClone(): MiniNode {
    return new MiniNode(this.nodeType, this.nodeName);
  }
  private descendants(): MiniElement[] {
    return this.childNodes.flatMap((child) =>
      child instanceof MiniElement ? [child, ...child.descendants()] : [],
    );
  }
  querySelectorAll(selector: string): MiniElement[] {
    return this.descendants().filter((element) => element.matches(selector));
  }
  querySelector(selector: string): MiniElement | null {
    return this.querySelectorAll(selector)[0] ?? null;
  }
}

class MiniText extends MiniNode {
  constructor(public data: string) {
    super(3, "#text");
  }
  override get textContent() {
    return this.data;
  }
  override set textContent(value: string) {
    this.data = value;
  }
  get nodeValue() {
    return this.data;
  }
  set nodeValue(value: string) {
    this.data = value;
  }
  protected override shallowClone() {
    return new MiniText(this.data);
  }
}

class MiniComment extends MiniNode {
  constructor(public data: string) {
    super(8, "#comment");
  }
  protected override shallowClone() {
    return new MiniComment(this.data);
  }
}

/** One compound selector: `tag.class#id[attr="x"]:not(...)`; other pseudo classes never match. */
function matchesCompound(element: MiniElement, compound: string): boolean {
  let rest = compound;
  while (rest) {
    const not = /^:not\(((?:[^()]|\([^()]*\))*)\)/u.exec(rest);
    const attr = /^\[\s*([\w:-]+)\s*(?:([~^$*|]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\]\s]+)))?\s*\]/u.exec(rest);
    const name = /^(\*|[a-zA-Z][\w-]*)/u.exec(rest);
    const mark = /^([.#])([\w-]+)/u.exec(rest);
    const pseudo = /^:{1,2}[\w-]+(?:\((?:[^()]|\([^()]*\))*\))?/u.exec(rest);
    const token = not ?? attr ?? mark ?? name ?? pseudo;
    if (!token) {
      throw new Error(`unsupported selector: ${compound}`);
    }
    let ok = false;
    if (not) {
      ok = !element.matches(not[1]!);
    } else if (attr) {
      const value = element.getAttribute(attr[1]!);
      const want = attr[3] ?? attr[4] ?? attr[5] ?? "";
      ok =
        value !== null &&
        (!attr[2] ||
          (attr[2] === "=" && value === want) ||
          (attr[2] === "^=" && value.startsWith(want)) ||
          (attr[2] === "$=" && value.endsWith(want)) ||
          (attr[2] === "*=" && value.includes(want)) ||
          (attr[2] === "~=" && value.split(/\s+/u).includes(want)));
    } else if (mark) {
      ok = mark[1] === "." ? element.classList.contains(mark[2]!) : element.id === mark[2];
    } else if (name) {
      ok = name[1] === "*" || name[1]!.toLowerCase() === element.localName;
    } else if (token[0] === ":disabled") {
      ok = element.hasAttribute("disabled") || element.disabled === true;
    }
    if (!ok) {
      return false;
    }
    rest = rest.slice(token[0].length);
  }
  return true;
}

function splitOutside(text: string, separator: RegExp): string[] {
  const parts: string[] = [];
  let depth = 0;
  let current = "";
  for (const char of text) {
    depth += char === "(" || char === "[" ? 1 : char === ")" || char === "]" ? -1 : 0;
    if (depth === 0 && separator.test(char)) {
      parts.push(current);
      current = "";
    } else {
      current += char;
    }
  }
  return [...parts, current].map((part) => part.trim()).filter(Boolean);
}

function matchesChain(element: MiniElement, chain: string[]): boolean {
  const [last, ...before] = chain.toReversed();
  if (!last || !matchesCompound(element, last)) {
    return false;
  }
  if (before.length === 0) {
    return true;
  }
  const direct = before[0] === ">";
  const ancestors = (direct ? before.slice(1) : before).toReversed();
  for (let node = element.parentElement; node; node = node.parentElement) {
    if (matchesChain(node, ancestors)) {
      return true;
    }
    if (direct) {
      return false;
    }
  }
  return false;
}

class MiniElement extends MiniNode {
  readonly attributeMap = new Map<string, string>();
  readonly style: Record<string, unknown>;
  scrollTop = 0;
  scrollLeft = 0;
  selectionStart = 0;
  selectionEnd = 0;
  disabled?: boolean;
  open?: boolean;
  private typedValue: string | undefined;
  // a custom element made with `new` gives no name here; a browser knows it then
  constructor(readonly localName: string = "x-custom", readonly namespaceURI: string = HTML_NS) {
    super(1, namespaceURI === HTML_NS ? localName.toUpperCase() : localName);
    const props = new Map<string, string>();
    this.style = {
      setProperty: (key: string, value: string) => void props.set(key, value),
      removeProperty: (key: string) => void props.delete(key),
      getPropertyValue: (key: string) => props.get(key) ?? "",
    };
  }
  get tagName() {
    return this.nodeName;
  }
  get attributes() {
    return [...this.attributeMap].map(([name, value]) => ({ name, value }));
  }
  getAttribute(name: string) {
    return this.attributeMap.get(name) ?? null;
  }
  setAttribute(name: string, value: unknown) {
    this.attributeMap.set(name, String(value));
  }
  setAttributeNS(_ns: string | null, name: string, value: unknown) {
    this.setAttribute(name, value);
  }
  removeAttribute(name: string) {
    this.attributeMap.delete(name);
  }
  hasAttribute(name: string) {
    return this.attributeMap.has(name);
  }
  toggleAttribute(name: string, force = !this.hasAttribute(name)) {
    if (force) {
      this.setAttribute(name, "");
    } else {
      this.removeAttribute(name);
    }
    return force;
  }
  get id() {
    return this.getAttribute("id") ?? "";
  }
  set id(value: string) {
    this.setAttribute("id", value);
  }
  get className() {
    return this.getAttribute("class") ?? "";
  }
  set className(value: string) {
    this.setAttribute("class", value);
  }
  get classList() {
    const read = () => new Set(this.className.split(/\s+/u).filter(Boolean));
    const write = (names: Set<string>) => (this.className = [...names].join(" "));
    return {
      contains: (name: string) => read().has(name),
      add: (...names: string[]) => write(new Set([...read(), ...names])),
      remove: (...names: string[]) => write(new Set([...read()].filter((name) => !names.includes(name)))),
      toggle: (name: string, force = !read().has(name)) => {
        const names = read();
        if (force) {
          names.add(name);
        } else {
          names.delete(name);
        }
        write(names);
        return force;
      },
    };
  }
  get dataset() {
    const attributeName = (key: string) => `data-${key.replace(/[A-Z]/gu, (c) => `-${c.toLowerCase()}`)}`;
    return new Proxy({} as Record<string, string | undefined>, {
      get: (_target, key) => this.getAttribute(attributeName(String(key))) ?? undefined,
      set: (_target, key, value) => {
        this.setAttribute(attributeName(String(key)), value);
        return true;
      },
      deleteProperty: (_target, key) => {
        this.removeAttribute(attributeName(String(key)));
        return true;
      },
      has: (_target, key) => this.hasAttribute(attributeName(String(key))),
    });
  }
  get children() {
    return this.childNodes.filter((child): child is MiniElement => child instanceof MiniElement);
  }
  get firstElementChild(): any {
    return this.children[0] ?? null;
  }
  get lastElementChild(): any {
    return this.children.at(-1) ?? null;
  }
  get childElementCount() {
    return this.children.length;
  }
  get value() {
    return this.typedValue ?? this.getAttribute("value") ?? "";
  }
  set value(value: string) {
    this.typedValue = value;
    this.selectionStart = this.selectionEnd = value.length;
  }
  get innerHTML() {
    return this.textContent;
  }
  set innerHTML(html: string) {
    this.replaceChildren(...parseHtml(html));
  }
  matches(selector: string): boolean {
    return splitOutside(selector, /,/u).some((part) =>
      matchesChain(this, splitOutside(part.replace(/\s*>\s*/gu, " > "), /\s/u)),
    );
  }
  closest(selector: string): MiniElement | null {
    for (let node: MiniElement | null = this; node; node = node.parentElement) {
      if (node.matches(selector)) {
        return node;
      }
    }
    return null;
  }
  focus() {
    miniDocument.activeElement = this;
  }
  blur() {
    miniDocument.activeElement = miniDocument.body;
  }
  click() {
    this.dispatchEvent(new MiniEvent("click", { bubbles: true, button: 0, detail: 1 }));
  }
  setSelectionRange(start: number, end: number) {
    this.selectionStart = start;
    this.selectionEnd = end;
  }
  checkVisibility() {
    return this.isConnected;
  }
  scrollTo() {}
  scrollIntoView() {}
  getAnimations() {
    return [];
  }
  hidePopover() {}
  showPopover() {}
  getBoundingClientRect() {
    return { x: 0, y: 0, top: 0, left: 0, right: 0, bottom: 0, width: 0, height: 0 };
  }
  getClientRects() {
    return [];
  }
  protected override shallowClone(): MiniElement {
    const copy = createElement(this.localName, this.namespaceURI);
    for (const [name, value] of this.attributeMap) {
      copy.setAttribute(name, value);
    }
    return copy;
  }
}
// A fixed size for everything: a viewport high enough that the virtualized thread mounts all rows of a short chat.
for (const [box, height] of [["client", 4_000], ["scroll", 4_000], ["offset", 40]] as const) {
  Object.defineProperty(MiniElement.prototype, `${box}Width`, { get: () => 1_000 });
  Object.defineProperty(MiniElement.prototype, `${box}Height`, { get: () => height });
}

class MiniTextArea extends MiniElement {
  readOnly = false;
}
class MiniInput extends MiniElement {}
class MiniButton extends MiniElement {}
class MiniAnchor extends MiniElement {}
class MiniDiv extends MiniElement {}

class MiniTemplate extends MiniElement {
  readonly content = new MiniNode(11, "#document-fragment");
  override set innerHTML(html: string) {
    this.content.replaceChildren(...parseHtml(html));
  }
  override get innerHTML() {
    return this.content.textContent;
  }
}

const ELEMENTS: Record<string, new (name: string) => MiniElement> = {
  template: MiniTemplate,
  textarea: MiniTextArea,
  input: MiniInput,
  button: MiniButton,
  a: MiniAnchor,
  div: MiniDiv,
};

function createElement(name: string, namespace: string = HTML_NS): MiniElement {
  const Known = namespace === HTML_NS ? ELEMENTS[name] : undefined;
  return Known ? new Known(name) : new MiniElement(name, namespace);
}

function convert(node: DefaultTreeAdapterTypes.ChildNode): MiniNode[] {
  if (node.nodeName === "#text") {
    return [new MiniText((node as DefaultTreeAdapterTypes.TextNode).value)];
  }
  if (node.nodeName === "#comment") {
    return [new MiniComment((node as DefaultTreeAdapterTypes.CommentNode).data)];
  }
  if (!("tagName" in node)) {
    return [];
  }
  const element = createElement(node.tagName, node.namespaceURI);
  for (const attr of node.attrs) {
    element.setAttribute(attr.name, attr.value);
  }
  element.append(...node.childNodes.flatMap(convert));
  return [element];
}

function parseHtml(html: string): MiniNode[] {
  return parseFragment(html).childNodes.flatMap(convert);
}

class MiniDocument extends MiniNode {
  readonly documentElement = new MiniElement("html");
  readonly head = new MiniElement("head");
  readonly body = new MiniElement("body");
  activeElement: MiniElement = this.body;
  readonly visibilityState = "visible";
  readonly hidden = false;
  readonly readyState = "complete";
  readonly baseURI = "http://localhost/";
  readonly fullscreenElement = null;
  constructor() {
    super(9, "#document");
    this.documentElement.append(this.head, this.body);
    this.appendChild(this.documentElement);
  }
  get defaultView() {
    return globalThis;
  }
  createElement(name: string) {
    return createElement(name.toLowerCase());
  }
  createElementNS(namespace: string, name: string) {
    return createElement(name, namespace);
  }
  createTextNode(data: string) {
    return new MiniText(data);
  }
  createComment(data: string) {
    return new MiniComment(data);
  }
  createDocumentFragment() {
    return new MiniNode(11, "#document-fragment");
  }
  importNode(node: MiniNode, deep?: boolean) {
    return node.cloneNode(deep);
  }
  getElementById(id: string) {
    return this.querySelector(`#${id}`);
  }
  getSelection() {
    return null;
  }
  hasFocus() {
    return true;
  }
}

const miniWindow = new MiniTarget();
const miniDocument = new MiniDocument();

class NoopObserver {
  observe() {}
  unobserve() {}
  disconnect() {}
  takeRecords() {
    return [];
  }
}

/** Puts the small DOM into the globals. Call it before the components are imported. */
export function installMiniDom(): void {
  const globals: Record<string, unknown> = {
    window: globalThis,
    self: globalThis,
    document: miniDocument,
    Node: MiniNode,
    Element: MiniElement,
    HTMLElement: MiniElement,
    SVGElement: class extends MiniElement {},
    HTMLTextAreaElement: MiniTextArea,
    HTMLInputElement: MiniInput,
    HTMLButtonElement: MiniButton,
    HTMLAnchorElement: MiniAnchor,
    HTMLDivElement: MiniDiv,
    CSS: { supports: () => true, escape: (text: string) => text },
    HTMLTemplateElement: MiniTemplate,
    HTMLImageElement: class extends MiniElement {},
    HTMLDialogElement: class extends MiniElement {},
    HTMLSelectElement: class extends MiniElement {},
    HTMLVideoElement: class extends MiniElement {},
    ShadowRoot: class extends MiniNode {},
    Document: MiniDocument,
    DocumentFragment: class extends MiniNode {},
    Text: MiniText,
    Comment: MiniComment,
    Event: MiniEvent,
    CustomEvent: MiniEvent,
    KeyboardEvent: MiniKeyboardEvent,
    ResizeObserver: NoopObserver,
    MutationObserver: NoopObserver,
    IntersectionObserver: NoopObserver,
    customElements: { define: () => undefined, get: () => undefined, whenDefined: () => new Promise(() => undefined) },
    getComputedStyle: () => ({ display: "block", getPropertyValue: () => "" }),
    matchMedia: () => ({ matches: false, addEventListener: () => undefined, removeEventListener: () => undefined }),
    requestAnimationFrame: (run: (time: number) => void) => setTimeout(() => run(0), 0),
    cancelAnimationFrame: (id: number) => clearTimeout(id),
    addEventListener: miniWindow.addEventListener.bind(miniWindow),
    removeEventListener: miniWindow.removeEventListener.bind(miniWindow),
    dispatchEvent: miniWindow.dispatchEvent.bind(miniWindow),
    location: new URL("http://localhost/"),
  };
  for (const [name, value] of Object.entries(globals)) {
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
}

/** Presses a key on `target` the way a browser does (bubbling, cancelable). */
export function pressKey(target: EventTarget, key: string): KeyboardEvent {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  target.dispatchEvent(event);
  return event;
}
