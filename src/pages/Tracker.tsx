import { Planned } from "../components/Planned";

export default function Tracker() {
  return (
    <Planned
      title="Tracker"
      description="Totals and top gifters for the current session."
      phase={6}
      summary="Session statistics need the event engine first. Only data the connector actually provides will be shown."
      includes={["Comments, gifts, likes, follows and shares", "Top gifters and recent activity", "Session-only: kept in memory, cleared on exit"]}
    />
  );
}
