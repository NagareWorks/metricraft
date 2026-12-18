import { importQuery, type Dialect, type Parse } from "./import.ts";
import type { Plan } from "./model.ts";
import { translator, type Locale } from "../data/translate";

// The parser counts UTF-8 bytes. A textarea selection uses UTF-16 indexes.
function selectError(editor: HTMLTextAreaElement, start: number, end: number) {
  const bytes = new TextEncoder().encode(editor.value);
  const decoder = new TextDecoder("utf-8", { ignoreBOM: true });
  const index = (pos: number) => decoder.decode(bytes.subarray(0, pos)).length;
  editor.focus();
  editor.setSelectionRange(index(start), index(end));
}

export function connectSource(
  locale: Locale,
  parse: Parse,
  build: (input: string) => string,
  apply: (plan: Plan) => void,
) {
  const t = translator(locale);
  const editor = document.querySelector<HTMLTextAreaElement>("#query-source")!;
  const dialect = document.querySelector<HTMLSelectElement>("#source-dialect")!;
  const load = document.querySelector<HTMLButtonElement>("#load-source")!;
  const status = document.querySelector<HTMLElement>("#source-status")!;

  function reset() {
    status.textContent = "";
    status.classList.remove("lab-error");
    load.disabled = editor.value.length === 0;
    load.textContent =
      dialect.value === "metricsql"
        ? t("Check MetricsQL")
        : t("Load into form");
  }
  reset();
  editor.addEventListener("input", reset);
  dialect.addEventListener("change", reset);
  load.addEventListener("click", () => {
    reset();
    const mode = dialect.value as Dialect;
    let next;
    try {
      next = importQuery(editor.value, mode, parse, build);
    } catch (error) {
      status.classList.add("lab-error");
      status.textContent =
        t("Couldn’t load this query. The form is unchanged.") +
        " " +
        (error instanceof Error ? error.message : String(error));
      if (
        error instanceof Error &&
        "start" in error &&
        "end" in error &&
        typeof error.start === "number" &&
        typeof error.end === "number" &&
        error.end > 0
      ) {
        selectError(editor, error.start, error.end);
      }
      return;
    }
    if (!next) {
      status.textContent =
        mode === "metricsql"
          ? t(
              "MetricsQL parsed. You can edit and copy the text here. The sample data runs PromQL from the form below.",
            )
          : t(
              "This PromQL parsed, but the form can’t represent every part. Edit and copy the text here. The form is unchanged.",
            );
      return;
    }
    apply(next);
    status.textContent = t(
      "Loaded. Edit the form below, then run the query. Your original text stays here.",
    );
  });
}
