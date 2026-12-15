import { expect, test } from "vitest";
import { Entry, edit_code } from "../../src/options/otp.ts";

test("normalising a copied code keeps the cursor beside the edited character", () => {
  const edit = edit_code(" 5lj3 - qkq2 ", 9);
  expect(edit.code).toBe("5LJ3QKQ2");
  expect(edit.position).toBe(5);
  expect(Entry.$is("Complete")(edit.state)).toBe(true);
  const partial = edit_code("5lj3-", 5);
  expect(partial.position).toBe(4);
  expect(Entry.$is("Incomplete")(partial.state)).toBe(true);
});

test("ambiguous digits and extra pasted text never become a usable pairing code", () => {
  for (const text of ["0ABC-2345", "Q1BC-2345", "OOAA-2345", "IIAA-2345", "Code ABCD-2345"]) {
    const edit = edit_code(text, text.length);
    expect(Entry.$is("Invalid")(edit.state)).toBe(true);
  }
  const corrected = edit_code("AABC-2345", 1);
  expect(Entry.$is("Complete")(corrected.state)).toBe(true);
});
