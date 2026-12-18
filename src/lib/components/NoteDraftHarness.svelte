<script lang="ts">
  // Test-only harness: instantiates NoteDraft inside a real component so its
  // $state/$effect runes work, and hands the instance to the test.
  import { untrack } from "svelte";
  import { NoteDraft } from "#lib/note-draft.svelte.ts";
  import type { NoteRecord } from "#lib/ipc.ts";

  let {
    record,
    onready,
  }: {
    record: NoteRecord;
    onready: (draft: NoteDraft, setRecord: (next: NoteRecord) => void) => void;
  } = $props();

  let current = $state<NoteRecord>(untrack(() => record));
  const draft = new NoteDraft({
    record: () => current,
    // Mirror the real containers: the saved record replaces the record prop
    // (the store does this in `saveNote`), otherwise the external watcher
    // would mistake the container's stale record for an external edit.
    onSaved: (result) => {
      current = result.record;
    },
  });
  untrack(() => {
    onready(draft, (next) => {
      current = next;
    });
  });
</script>

<div data-testid="note-draft-harness">{draft.body}</div>
