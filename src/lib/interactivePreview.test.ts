import { describe, expect, it } from "vitest";
import { decidePreviewQuality } from "./interactivePreview";

describe("decidePreviewQuality", () => {
  it("uses full quality when nothing is in flight", () => {
    expect(decidePreviewQuality({ inFlight: false, settleFull: false })).toEqual({
      quality: "full",
      scheduleSettleAfterRender: false,
    });
  });

  it("uses interactive quality while another render is in flight", () => {
    expect(decidePreviewQuality({ inFlight: true, settleFull: false })).toEqual({
      quality: "interactive",
      scheduleSettleAfterRender: true,
    });
  });

  it("forced settle always renders full quality even while in flight", () => {
    expect(decidePreviewQuality({ inFlight: true, settleFull: true })).toEqual({
      quality: "full",
      scheduleSettleAfterRender: false,
    });
    expect(decidePreviewQuality({ inFlight: false, settleFull: true })).toEqual({
      quality: "full",
      scheduleSettleAfterRender: false,
    });
  });
});
