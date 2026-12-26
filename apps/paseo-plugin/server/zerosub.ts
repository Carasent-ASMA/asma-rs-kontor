import { z } from "zod";

export const zerosubState = z.object({
  version: z.literal(1), autoSwitch: z.literal(true),
  accounts: z.array(z.object({
    family: z.string(), status: z.string(), auth: z.string(), disabled: z.boolean(), limitedUntil: z.string().nullable(), ceilingHit: z.boolean().optional(),
  })),
});
export type ZeroSubAccount = z.infer<typeof zerosubState>["accounts"][number];
/** One ZeroSub account has room exactly under Limit switch's rule. */
export function zerosubAccountReady(account: ZeroSubAccount): boolean {
  return account.status === "ready" && account.auth === "subscription" && !account.disabled
    && !account.limitedUntil && !account.ceilingHit;
}
