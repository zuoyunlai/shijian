<script lang="ts">
  // The "new from template" form: one small dialog per credential template.
  // Submitting writes the filled fields as `key: value` lines and creates a
  // secret note through the backend (encrypted when the vault is unlocked).

  import { siteIcon } from "#lib/ipc.ts";
  import { createFromTemplate } from "#lib/stores.svelte.ts";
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

  async function submit(event: SubmitEvent): Promise<void> {
    event.preventDefault();
    if (!def || busy || !hasAnyValue) return;
    busy = true;
    error = null;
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
        {#if error}
          <p class="error" role="alert">{error}</p>
        {/if}
        <div class="actions">
          <button type="submit" class="primary" disabled={busy || !hasAnyValue}>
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
    max-width: 320px;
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
