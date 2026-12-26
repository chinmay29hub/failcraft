# workspace/inspector

Right-hand panel that edits the selected box. Fields are generated from the JSON Schema of the box (`@failcraft/sim-flashsale-ui` `schema.ts`, from `schema/generated/`), not hand-written per box.

- `inspector.tsx` - panel, grouping, validation messages and help text.
- `schema-field.tsx` - maps a schema property to a widget; handles units (ms to ns, see `lib/workspace/units.ts`).
- `widgets.tsx` - number, enum, toggle and similar inputs. `dist-field.tsx` - distribution editor.
- `connections.tsx` - incoming/outgoing links of the box.

Adding a box setting usually needs no change here: change the Rust schema, run `make schema`. Tests: `test/inspector.test.tsx`, `test/box-settings.test.ts`.
