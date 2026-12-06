import { createRoot, createStore } from "solid-js";
import { immediateWrite } from "@core/helpers/immediateWrite";
import { errorMessage } from "@core/helpers/errors";

export type ToastVariant = "info" | "success" | "error";
export type ToastAction = { label: string, run: () => void };
export type Toast = { id: number, message: string, variant: ToastVariant, action?: ToastAction };

function useToastStateInner() {
  const [toasts, writeToasts] = createStore<Toast[]>([]);
  const setToasts = immediateWrite(writeToasts);
  let nextId = 0;

  function pushToast(message: string, variant: ToastVariant = "info", durationMs = 4500, action?: ToastAction) {
    const id = nextId++;
    setToasts(list => {
      list.push(action ? { id, message, variant, action } : { id, message, variant });
    });
    if (durationMs > 0) setTimeout(() => dismissToast(id), durationMs);
  }

  function pushError(error: unknown) {
    pushToast(errorMessage(error), "error", 7000);
  }

  function dismissToast(id: number) {
    setToasts(list => list.filter(toast => toast.id !== id));
  }

  return { toasts, pushToast, pushError, dismissToast };
}

const useToastState = createRoot(useToastStateInner);
export default useToastState;
