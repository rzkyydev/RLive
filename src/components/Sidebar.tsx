import { NAV } from "../app/nav";
import { Icon } from "../lib/icons";
import { STATUS_LABEL } from "../lib/connection";
import { useApp } from "../stores/appStore";
import { useConnection } from "../stores/connectionStore";
import { TONE } from "./ConnectionPanel";
import { StatusDot } from "./StatusDot";

export function Sidebar() {
  const page = useApp((s) => s.page);
  const setPage = useApp((s) => s.setPage);
  const collapsed = useApp((s) => s.settings?.ui.sidebar_collapsed ?? false);
  const toggle = useApp((s) => s.toggleSidebar);
  const status = useConnection((s) => s.state.status);

  return (
    <nav
      aria-label="Main"
      className={`flex shrink-0 flex-col border-r border-line bg-surface transition-[width] duration-150 ${
        collapsed ? "w-14" : "w-52"
      }`}
    >
      <div className={`flex h-12 items-center gap-2 px-4 ${collapsed ? "justify-center px-0" : ""}`}>
        <span className="size-2.5 rounded-full bg-live" aria-hidden="true" />
        {!collapsed && <span className="text-[15px] font-semibold tracking-tight">RLive</span>}
      </div>

      <ul className="flex flex-1 flex-col gap-0.5 px-2 py-1">
        {NAV.map((item) => {
          const active = item.id === page;
          return (
            <li key={item.id}>
              <button
                type="button"
                onClick={() => setPage(item.id)}
                aria-current={active ? "page" : undefined}
                title={collapsed ? item.label : undefined}
                className={`flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-left transition-colors ${
                  collapsed ? "justify-center px-0" : ""
                } ${active ? "bg-raised text-ink" : "text-mute hover:bg-raised/60 hover:text-ink"}`}
              >
                <span className={active ? "text-accent" : ""}>
                  <Icon name={item.icon} />
                </span>
                {!collapsed && <span className="truncate">{item.label}</span>}
              </button>
            </li>
          );
        })}
      </ul>

      <div className="border-t border-line p-2">
        <div
          className={`flex h-8 items-center gap-2 px-2.5 text-mute ${collapsed ? "justify-center px-0" : ""}`}
          title={`TikTok LIVE: ${STATUS_LABEL[status]}`}
        >
          <StatusDot tone={TONE[status]} />
          {!collapsed && <span>{STATUS_LABEL[status]}</span>}
        </div>
        <button
          type="button"
          onClick={() => void toggle()}
          aria-label={collapsed ? "Expand sidebar" : "Collapse sidebar"}
          className={`flex h-8 w-full items-center gap-2.5 rounded-md px-2.5 text-faint transition-colors hover:bg-raised/60 hover:text-ink ${
            collapsed ? "justify-center px-0" : ""
          }`}
        >
          <Icon name={collapsed ? "chevronRight" : "chevronLeft"} />
          {!collapsed && <span>Collapse</span>}
        </button>
      </div>
    </nav>
  );
}
