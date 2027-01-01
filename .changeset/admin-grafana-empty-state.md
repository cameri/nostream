---
---

fix(admin): show an empty state instead of four Grafana error pages when GRAFANA_URL is not set

The console framed its four Grafana panels at the compiled-in fallback `http://127.0.0.1:7777` even when no Grafana was configured, which is the default deployment, so the Charts section showed four error pages. Both servers now tell the page whether `GRAFANA_URL` is set (`{{grafana_configured}}`); without it the console shows a muted "No Grafana is configured" card in place of the panels and hides the header's Grafana link.
