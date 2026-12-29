<script lang="ts">
  // The "new from template" form: one small dialog per credential template.
  // Submitting writes the filled fields as `key: value` lines and creates a
  // secret note through the backend (encrypted when the vault is unlocked).

  import { siteIcon } from "#lib/ipc.ts";
  import {
    createAgentAliasNote,
    createFromTemplate,
    requestUnlock,
  } from "#lib/stores.svelte.ts";
  import { store } from "#lib/store-state.svelte.ts";
  import { trapFocus } from "#lib/focus.ts";
  import { t } from "#lib/i18n.svelte.ts";
  import {
    serializeTemplateBody,
    templateById,
    type TemplateId,
  } from "#lib/templates.ts";

  let { template, onclose }: { template: TemplateId; onclose: () => void } =
    $props();

  const def = $derived(templateById(template));
  let values = $state<Record<string, string>>({});
  let busy = $state(false);
  let error = $state<string | null>(null);

  const hasAnyValue = $derived(
    (def?.fields ?? []).some((field) => (values[field.key] ?? "").trim() !== ""),
  );
  /** Agent credentials are always encrypted, so both fields and a vault are required. */
  const isAgent = $derived(def?.id === "agent");
  /** The todo template is a dynamic list of task lines instead of fixed fields. */
  const isTodo = $derived(def?.id === "todo");
  let todoRows = $state<Array<{ text: string; due: string }>>([
    { text: "", due: "" },
  ]);
  const todoValid = $derived(
    todoRows.some((row) => row.text.trim() !== ""),
  );

  function addTodoRow(): void {
    todoRows = [...todoRows, { text: "", due: "" }];
  }

  function removeTodoRow(index: number): void {
    todoRows = todoRows.filter((_, i) => i !== index);
  }
  const vaultConfigured = $derived(store.vaultStatus?.configured === true);
  const vaultUnlocked = $derived(
    vaultConfigured && store.vaultStatus?.unlocked === true,
  );
  const agentFieldsFilled = $derived(
    (values.alias ?? "").trim() !== "" && (values.secret ?? "").trim() !== "",
  );
  const canSubmit = $derived(
    isTodo
      ? todoValid
      : isAgent
        ? agentFieldsFilled && vaultUnlocked
        : hasAnyValue,
  );

  async function submit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!def || busy || !canSubmit) return;
    busy = true;
    error = null;
    if (isAgent) {
      const record = await createAgentAliasNote(
        values.alias ?? "",
        values.secret ?? "",
      );
      busy = false;
      if (record) {
        onclose();
      } else {
        error = store.error ?? t("templates.createFailed");
      }
      return;
    }
    if (isTodo) {
      // Each filled row becomes one GFM task line; the due date rides along as
      // the `@YYYY-MM-DD` suffix the todo view and reminders already parse.
      const body = todoRows
        .map((row) => {
          const text = row.text.replace(/\s+/g, " ").trim();
          if (!text) return "";
          return `- [ ] ${text}${row.due ? ` @${row.due}` : ""}`;
        })
        .filter((line) => line !== "")
        .join("\n");
      const record = await createFromTemplate("todo", body);
      busy = false;
      if (record) {
        onclose();
      } else {
        error = store.error ?? t("templates.createFailed");
      }
      return;
    }
    const record = await createFromTemplate(
      def.id,
      serializeTemplateBody(def, values),
    );
    busy = false;
    if (record) {
      // Warm the favicon cache for cards that name a web address (login site,
      // API base URL), so the logo is there the moment the card shows it.
      const site =
        def.id === "login"
          ? (values.site ?? "").trim()
          : def.id === "apikey"
            ? (values.baseUrl ?? "").trim()
            : "";
      if (site) void siteIcon(site).catch(() => {});
      onclose();
    } else {
      error = store.error ?? t("templates.createFailed");
    }
  }

  function dismiss(): void {
    if (!busy) onclose();
  }

  function onBackdrop(event: MouseEvent): void {
    if (event.target === event.currentTarget) dismiss();
  }

  function onKeyDown(event: KeyboardEvent): void {
    if (event.key === "Escape" && !event.defaultPrevented) {
      event.preventDefault();
      dismiss();
    }
  }
</script>

{#if def}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="backdrop" role="presentation" onclick={onBackdrop} onkeydown={onKeyDown}>
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      use:trapFocus
      aria-label={t("templates.newTitle", t(def.labelKey))}
    >
      <form class="form" onsubmit={(event) => void submit(event)}>
        <h3>{t("templates.newTitle", t(def.labelKey))}</h3>
        {#if isTodo}
          <div class="todo-list">
            {#each todoRows as row, index (index)}
              <div class="todo-item">
                <input
                  class="todo-text"
                  type="text"
                  placeholder={t("templates.fields.todoPlaceholder")}
                  aria-label={t("templates.fields.todoText")}
                  value={row.text}
                  spellcheck="false"
                  oninput={(event) => {
                    todoRows = todoRows.map((item, i) =>
                      i === index
                        ? { ...item, text: event.currentTarget.value }
                        : item,
                    );
                    error = null;
                  }}
                />
                <div class="todo-meta">
                  <input
                    class="todo-due"
                    type="date"
                    aria-label={t("templates.fields.todoDue")}
                    value={row.due}
                    oninput={(event) => {
                      todoRows = todoRows.map((item, i) =>
                        i === index
                          ? { ...item, due: event.currentTarget.value }
                          : item,
                      );
                    }}
                  />
                  {#if todoRows.length > 1}
                    <button
                      type="button"
                      class="todo-remove"
                      title={t("templates.fields.removeTodo")}
                      aria-label={t("templates.fields.removeTodo")}
                      onclick={() => removeTodoRow(index)}
                    >
                      ×
                    </button>
                  {/if}
                </div>
              </div>
            {/each}
          </div>
          <button type="button" class="add-todo" onclick={addTodoRow}>
            <svg
              viewBox="0 0 24 24"
              width="12"
              height="12"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              aria-hidden="true"
            >
              <path d="M12 5v14M5 12h14" />
            </svg>
            {t("templates.fields.addTodo")}
          </button>
        {:else}
          {#each def.fields as field (field.key)}
          {@const id = `template-field-${def.id}-${field.key}`}
          <div class="field">
            <label for={id}>{t(field.labelKey)}</label>
            <input
              {id}
              class="input"
              type={field.inputType === "password" ? "password" : "text"}
              inputmode={field.inputType === "url" ? "url" : undefined}
              value={values[field.key] ?? ""}
              placeholder={field.placeholder ?? ""}
              autocomplete={field.inputType === "password" ? "new-password" : "off"}
              spellcheck="false"
              oninput={(event) => {
                values = { ...values, [field.key]: event.currentTarget.value };
                error = null;
              }}
            />
          </div>
          {/each}
        {/if}
        {#if isAgent && !vaultUnlocked}
          <p class="vault-hint" role="status">
            {vaultConfigured
              ? t("templates.agentVaultLocked")
              : t("templates.agentVaultUnset")}
            {#if vaultConfigured}
              <button
                type="button"
                class="link"
                onclick={() => requestUnlock()}
              >
                {t("vault.unlockAction")}
              </button>
            {/if}
          </p>
        {/if}
        {#if error}
          <p class="error" role="alert">{error}</p>
        {/if}
        <div class="actions">
          <button type="submit" class="primary" disabled={busy || !canSubmit}>
            {busy ? t("templates.creating") : t("templates.create")}
          </button>
          <button type="button" class="ghost" onclick={dismiss} disabled={busy}>
            {t("templates.cancel")}
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 100;
    display: flex;
    align-items: center;
    justify-content: center;
    padding: var(--space-6);
    background: var(--overlay);
    backdrop-filter: blur(2px);
  }

  .dialog {
    box-sizing: border-box;
    width: 100%;
    max-width: 340px;
    max-height: calc(100vh - 48px);
    display: flex;
    flex-direction: column;
    overflow-y: auto;
    padding: var(--space-6);
    border: 1px solid var(--popover-border);
    border-radius: var(--radius-xl);
    background: var(--popover);
    color: var(--popover-foreground);
    box-shadow: var(--shadow-popover);
  }

  .form {
    display: flex;
    flex-direction: column;
    gap: var(--space-4);
  }

  h3 {
    margin: 0;
    color: var(--foreground);
    font-size: var(--text-lg);
    font-weight: 600;
  }

  .field {
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }

  label {
    color: var(--muted-foreground);
    font-size: var(--text-sm);
    font-weight: 600;
  }

  .input {
    box-sizing: border-box;
    width: 100%;
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-sm);
    background: var(--card);
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
  }

  .error {
    margin: 0;
    color: var(--destructive);
    font-size: var(--text-sm);
  }

  /* One task row is a small card: the text field takes the full width, the
     optional due date and the remove button sit on a quiet second line. */
  .todo-list {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
  }

  .todo-item {
    display: flex;
    flex-direction: column;
    gap: var(--space-3);
    padding: var(--space-3) var(--space-4);
    border: 1px solid var(--input);
    border-radius: var(--radius-md);
    background: var(--card);
  }

  .todo-item:focus-within {
    border-color: var(--ring);
    box-shadow: 0 0 0 3px color-mix(in oklab, var(--ring) 20%, transparent);
  }

  .todo-text {
    width: 100%;
    padding: 0;
    border: none;
    background: transparent;
    color: var(--foreground);
    font: inherit;
    font-size: var(--text-md);
    line-height: var(--lh-ui);
  }

  .todo-text::placeholder {
    color: var(--muted-foreground);
  }

  .todo-text:focus {
    outline: none;
  }

  .todo-meta {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }

  .todo-due {
    flex: none;
    min-height: 28px;
    padding: 0 var(--space-3);
    border: 1px solid var(--border);
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    color-scheme: inherit;
  }

  .todo-due:focus {
    outline: none;
    border-color: var(--ring);
    color: var(--foreground);
  }

  .todo-remove {
    flex: none;
    margin-left: auto;
    width: 28px;
    height: 28px;
    padding: 0;
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-lg);
    line-height: 1;
    cursor: pointer;
  }

  .todo-remove:hover {
    background: var(--destructive-soft);
    color: var(--destructive);
  }

  .add-todo {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: var(--space-2);
    width: 100%;
    padding: var(--space-3);
    border: 1px dashed var(--border);
    border-radius: var(--radius-md);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .add-todo:hover {
    border-style: solid;
    border-color: var(--primary);
    background: var(--primary-surface);
    color: var(--primary);
  }

  .vault-hint {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--space-2);
    margin: 0;
    color: var(--warning);
    font-size: var(--text-sm);
    line-height: var(--lh-ui);
  }

  .actions {
    display: flex;
    align-items: center;
    gap: var(--space-4);
    padding-top: var(--space-1);
  }

  .primary {
    padding: var(--space-3) var(--space-6);
    border: none;
    border-radius: var(--radius-sm);
    background: var(--primary);
    color: var(--primary-foreground);
    font: inherit;
    font-size: var(--text-sm);
    font-weight: 600;
    cursor: pointer;
  }

  .primary:disabled {
    opacity: 0.5;
    cursor: default;
  }

  .ghost {
    padding: var(--space-3) var(--space-5);
    border: none;
    border-radius: var(--radius-sm);
    background: transparent;
    color: var(--muted-foreground);
    font: inherit;
    font-size: var(--text-sm);
    cursor: pointer;
  }

  .ghost:hover:not(:disabled) {
    background: var(--accent);
    color: var(--accent-foreground);
  }
</style>
