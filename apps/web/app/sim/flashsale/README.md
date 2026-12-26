# app/sim/flashsale

`page.tsx` - the workspace at `/sim/flashsale/`. A server component that passes only the story titles and box links the report cites (`toReportSources`) to the client `Workspace` (`components/workspace/`). What loads is chosen by the URL fragment (`#preset=`, `#design=`, `#run=`, `#d=`). Static pages cannot read fragments, so all loading happens in the browser.
