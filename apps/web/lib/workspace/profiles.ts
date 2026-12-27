import type { Profile } from "@failcraft/schema-ts";
import { ProfileError, parseProfile } from "@failcraft/sim-flashsale-ui";

export const MAX_PROFILE_BYTES = 1024 * 1024;

export async function readProfileFile(file: File): Promise<Profile> {
  if (file.size > MAX_PROFILE_BYTES) throw new ProfileError("This profile is larger than 1 MB.");
  const text = await file.text();
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new ProfileError("This file is not valid JSON.");
  }
  return parseProfile(value);
}
