import styles from "./Markdown.module.scss";
import { createEffect, createMemo } from "solid-js";
import { marked } from "marked";
import DOMPurify from "dompurify";
import { safeInvoke } from "@core/helpers/safeInvoke";

// Text from a forge is untrusted. Pictures and links lose their addresses here: pictures are fetched in Rust and come
// back as data, links open in the browser on a click, so nothing in the text can load into or move the app window.
function clean(text: string): string {
  const html = marked.parse(text, { async: false, gfm: true, breaks: true });
  DOMPurify.addHook("afterSanitizeAttributes", node => {
    if (node.tagName === "IMG") {
      const src = node.getAttribute("src");
      node.removeAttribute("src");
      node.removeAttribute("srcset");
      if (src) node.setAttribute("data-src", src);
    } else if (node.tagName === "A") {
      const href = node.getAttribute("href");
      node.removeAttribute("href");
      node.removeAttribute("target");
      if (href) node.setAttribute("data-href", href);
    }
  });
  try {
    return DOMPurify.sanitize(html, { FORBID_TAGS: ["style", "form", "iframe", "video", "audio", "source"], FORBID_ATTR: ["style"] });
  } finally {
    DOMPurify.removeHook("afterSanitizeAttributes");
  }
}

function linkOf(target: EventTarget | null): string | null {
  const link = target instanceof Element ? target.closest("[data-href]") : null;
  const href = link?.getAttribute("data-href") ?? null;
  return href && /^https?:\/\//i.test(href) ? href : null;
}

type MarkdownProps = { text: string, repository: string | null, class?: string, empty?: string };

function Markdown(props: MarkdownProps) {
  let element: HTMLDivElement | undefined;
  const html = createMemo(() => (props.text.trim() ? clean(props.text) : ""));

  function showPictures(root: HTMLElement, repository: string | null) {
    for (const picture of root.querySelectorAll<HTMLImageElement>("img[data-src]")) {
      const url = picture.getAttribute("data-src") ?? "";
      const asLink = () => {
        const link = document.createElement("a");
        link.setAttribute("data-href", url);
        link.textContent = picture.getAttribute("alt") || url;
        picture.replaceWith(link);
      };
      if (!repository) {
        asLink();
        continue;
      }
      safeInvoke("forge_picture", { repository, url }).then(found => {
        if (!picture.isConnected) return;
        if (found) picture.src = found;
        else asLink();
      }, () => {
        if (picture.isConnected) asLink();
      });
    }
  }

  createEffect(() => ({ html: html(), repository: props.repository }), shown => {
    if (!element) return;
    element.innerHTML = shown.html;
    showPictures(element, shown.repository);
  });

  return (
    <div
      ref={element}
      class={[styles.Markdown, props.class ?? "", { [styles.Empty]: !html() }]}
      data-empty={props.empty ?? "No description"}
      onClick={event => {
        const url = linkOf(event.target);
        if (!url) return;
        event.preventDefault();
        void safeInvoke("open_link", { url }).catch(() => undefined);
      }}
    />
  );
}

export default Markdown;
