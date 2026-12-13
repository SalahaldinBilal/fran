import styles from "./ImageDiff.module.scss";
import { Match, Show, Switch, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { FileQuestion } from "@core/icons";
import { safeInvoke } from "@core/helpers/safeInvoke";
import { errorMessage } from "@core/helpers/errors";
import { formatBytes } from "@core/helpers";
import EmptyState from "@core/components/EmptyState/EmptyState";
import Spinner from "@core/components/Spinner/Spinner";
import { DiffSide } from "@core/types";

export type ImageMode = "twoUp" | "swipe" | "onion" | "difference";

const MIME: Record<string, string> = {
  png: "image/png",
  apng: "image/apng",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  jfif: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
  cur: "image/x-icon",
  svg: "image/svg+xml",
};

function extension(path: string): string {
  const name = path.slice(path.lastIndexOf("/") + 1);
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}

export function isImagePath(path: string): boolean {
  return extension(path) in MIME;
}

export function isSvgPath(path: string): boolean {
  return extension(path) === "svg";
}

type Picture = { url: string, width: number, height: number, bytes: number };

type Loaded = { old: Picture | null, new: Picture | null };

type Wanted = { checkout: string, path: string, commit: string | null, version: number };

function decode(url: string): Promise<{ width: number, height: number }> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => resolve({ width: image.naturalWidth, height: image.naturalHeight });
    image.onerror = () => reject(new Error("This picture can't be shown"));
    image.src = url;
  });
}

async function loadSide(wanted: Wanted, side: DiffSide, urls: string[]): Promise<Picture | null> {
  const bytes = await safeInvoke("git_diff_image", { checkout: wanted.checkout, path: wanted.path, commit: wanted.commit, side });
  if (bytes.byteLength === 0) return null;
  const url = URL.createObjectURL(new Blob([bytes], { type: MIME[extension(wanted.path)] }));
  urls.push(url);
  return { url, bytes: bytes.byteLength, ...(await decode(url)) };
}

// Both sides of a picture. `version` reads them again when the file changed.
function ImageDiff(props: Wanted & { mode: ImageMode }) {
  const [loaded, setLoaded] = createSignal<Loaded | null>(null, { ownedWrite: true });
  const [failed, setFailed] = createSignal<string | null>(null, { ownedWrite: true });
  const [split, setSplit] = createSignal(50);
  const [opacity, setOpacity] = createSignal(50);
  const [space, setSpace] = createSignal({ width: 0, height: 0 }, { ownedWrite: true });
  let request = 0;
  let shownUrls: string[] = [];

  function release(urls: string[]) {
    for (const url of urls) URL.revokeObjectURL(url);
  }

  async function load(wanted: Wanted) {
    const id = ++request;
    const urls: string[] = [];
    try {
      const [old, next] = await Promise.all([loadSide(wanted, "old", urls), loadSide(wanted, "new", urls)]);
      if (id !== request) {
        release(urls);
        return;
      }
      release(shownUrls);
      shownUrls = urls;
      setFailed(null);
      setLoaded({ old, new: next });
    } catch (error) {
      release(urls);
      if (id !== request) return;
      setFailed(errorMessage(error));
    }
  }

  createEffect(
    () => ({ checkout: props.checkout, path: props.path, commit: props.commit, version: props.version }),
    wanted => void load(wanted),
  );

  onCleanup(() => {
    request += 1;
    release(shownUrls);
  });

  const both = createMemo(() => {
    const current = loaded();
    return current?.old && current.new ? { old: current.old, new: current.new } : null;
  });

  // One frame both pictures fit in, scaled down to the space there is, never up.
  const frame = createMemo(() => {
    const pair = both();
    if (!pair) return null;
    const width = Math.max(pair.old.width, pair.new.width, 1);
    const height = Math.max(pair.old.height, pair.new.height, 1);
    const room = space();
    const scale = Math.min(1, room.width > 0 ? room.width / width : 1, room.height > 0 ? room.height / height : 1);
    return { width: width * scale, height: height * scale, scale };
  });

  const resized = new ResizeObserver(entries => {
    const box = entries[0]?.contentRect;
    if (box) setSpace({ width: box.width, height: box.height });
  });
  onCleanup(() => resized.disconnect());

  function stage(element: HTMLDivElement) {
    resized.disconnect();
    resized.observe(element);
  }

  // Each picture's place in the frame. Swiping shows the old one left of the handle and the new one right of it, and
  // onion skin fades one out as the other fades in.
  function placed(picture: Picture, side: DiffSide) {
    const { scale, width: frameWidth } = frame() ?? { scale: 1, width: 0 };
    const width = picture.width * scale;
    const cut = (split() / 100) * frameWidth;
    const shown = side === "new" ? opacity() : 100 - opacity();
    return {
      width: `${width}px`,
      height: `${picture.height * scale}px`,
      opacity: mode() === "onion" ? String(shown / 100) : "1",
      "clip-path": mode() !== "swipe" ? "none" : side === "new" ? `inset(0 0 0 ${cut}px)` : `inset(0 ${Math.max(0, width - cut)}px 0 0)`,
    };
  }

  function dragSplit(event: PointerEvent) {
    const target = event.currentTarget as HTMLElement;
    event.preventDefault();
    target.setPointerCapture(event.pointerId);
    function follow(moved: PointerEvent) {
      const box = target.getBoundingClientRect();
      setSplit(Math.max(0, Math.min(100, ((moved.clientX - box.left) / Math.max(box.width, 1)) * 100)));
    }
    function stop() {
      target.removeEventListener("pointermove", follow);
      target.removeEventListener("pointerup", stop);
      target.removeEventListener("pointercancel", stop);
    }
    follow(event);
    target.addEventListener("pointermove", follow);
    target.addEventListener("pointerup", stop);
    target.addEventListener("pointercancel", stop);
  }

  const mode = createMemo<ImageMode>(() => (both() ? props.mode : "twoUp"));

  return (
    <div class={styles.ImageDiff}>
      <Switch>
        <Match when={failed()}>
          {message => (
            <div class={styles.Center}>
              <EmptyState icon={FileQuestion} title="Can't show this picture" description={message()} />
            </div>
          )}
        </Match>
        <Match when={!loaded()}>
          <div class={styles.Center}>
            <Spinner size={16} />
          </div>
        </Match>
        <Match when={mode() === "twoUp"}>
          <div class={styles.TwoUp}>
            <Show when={loaded()?.old}>
              {picture => <Side label="Before" picture={picture()} removed />}
            </Show>
            <Show when={loaded()?.new}>
              {picture => <Side label="After" picture={picture()} />}
            </Show>
          </div>
        </Match>
        <Match when={both()}>
          {pair => (
            <div class={styles.Layered}>
              <div ref={stage} class={styles.Stage}>
                <div
                  class={[styles.Frame, { [styles.Dark]: mode() === "difference", [styles.Swipe]: mode() === "swipe" }]}
                  style={{ width: `${frame()?.width ?? 0}px`, height: `${frame()?.height ?? 0}px` }}
                  onPointerDown={event => {
                    if (mode() === "swipe") dragSplit(event);
                  }}
                >
                  <div class={{ [styles.Onion]: mode() === "onion" }}>
                    <img class={styles.Layer} src={pair().old.url} style={placed(pair().old, "old")} alt="" draggable={false} />
                    <img class={[styles.Layer, { [styles.Difference]: mode() === "difference" }]} src={pair().new.url} style={placed(pair().new, "new")} alt="" draggable={false} />
                  </div>
                  <Show when={mode() === "swipe"}>
                    <div class={styles.Handle} style={{ left: `${split()}%` }} />
                  </Show>
                </div>
              </div>
              <div class={styles.Footer}>
                <Caption label="Before" picture={pair().old} removed />
                <Show when={mode() === "onion"}>
                  <input class={styles.Slider} type="range" min="0" max="100" value={opacity()} onInput={event => setOpacity(Number(event.currentTarget.value))} />
                </Show>
                <Show when={mode() === "swipe"}>
                  <input class={styles.Slider} type="range" min="0" max="100" value={split()} onInput={event => setSplit(Number(event.currentTarget.value))} />
                </Show>
                <Caption label="After" picture={pair().new} />
              </div>
            </div>
          )}
        </Match>
      </Switch>
    </div>
  );
}

function Side(props: { label: string, picture: Picture, removed?: boolean }) {
  return (
    <div class={styles.Side}>
      <div class={styles.SideStage}>
        <img class={[styles.Picture, props.removed ? styles.Old : styles.New]} src={props.picture.url} alt="" draggable={false} />
      </div>
      <Caption label={props.label} picture={props.picture} removed={props.removed} />
    </div>
  );
}

function Caption(props: { label: string, picture: Picture, removed?: boolean }) {
  return (
    <div class={styles.Caption}>
      <span class={props.removed ? styles.LabelOld : styles.LabelNew}>{props.label}</span>
      <span>
        {props.picture.width} × {props.picture.height}
      </span>
      <span>{formatBytes(props.picture.bytes)}</span>
    </div>
  );
}

export default ImageDiff;
