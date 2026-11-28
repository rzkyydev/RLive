import { EventFeed } from "../components/EventFeed";
import { PageHeader } from "../components/PageHeader";
import { Simulator } from "../components/Simulator";

export default function LiveEvents() {
  return (
    <>
      <PageHeader
        title="Live Events"
        description="Every chat, gift, follow, like, share and join as it happens. Events from TikTok LIVE (once connected on Overview) and from the simulator appear together."
      />
      <div className="flex flex-col gap-4">
        <Simulator />
        <EventFeed />
      </div>
    </>
  );
}
