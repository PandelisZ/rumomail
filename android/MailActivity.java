package com.rumomail.preview;

import android.animation.ValueAnimator;
import android.app.*;
import android.content.*;
import android.graphics.Color;
import android.graphics.Typeface;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.security.keystore.*;
import android.text.Editable;
import android.text.InputType;
import android.text.style.StyleSpan;
import android.util.Base64;
import android.view.*;
import android.widget.*;
import dev.gpui.mobile.GpuiInputActivity;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import java.util.*;
import javax.crypto.*;
import javax.crypto.spec.GCMParameterSpec;
import org.json.*;

// GPUI owns navigation and mail state. Use Android's editors for selection,
// accessibility, password input and IME composition.
public final class MailActivity extends GpuiInputActivity {
  private static native boolean validAddresses(String text);

  private static native void submit(String response);

  private static final String ALIAS = "rumomail.accounts.v1";
  private static final int PICK = 31, SAVE = 32;
  private File export;
  private JSONArray attachments;
  private LinearLayout chips;
  private boolean importing;

  public String bridge(String payload) throws Exception {
    JSONObject p = new JSONObject(payload);
    String op = p.getString("op");
    if (op.equals("secret")) return secret(p);
    if (op.equals("minute")) {
      Calendar now = Calendar.getInstance();
      return Integer.toString(60 * now.get(Calendar.HOUR_OF_DAY) + now.get(Calendar.MINUTE));
    }
    if (op.equals("motion")) return ValueAnimator.areAnimatorsEnabled() ? "on" : "off";
    runOnUiThread(
        () -> {
          if (isFinishing() || isDestroyed()) return;
          try {
            if (op.equals("alerts")) {
              if (android.os.Build.VERSION.SDK_INT >= 33
                  && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != 0)
                requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 42);
              else
                startActivity(
                    new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, getPackageName()));
            } else if (op.equals("notify")) {
              NotificationManager manager = getSystemService(NotificationManager.class);
              if (!manager.areNotificationsEnabled()) return;
              manager.createNotificationChannel(
                  new NotificationChannel(
                      "mail", "New mail", NotificationManager.IMPORTANCE_DEFAULT));
              PendingIntent tap =
                  PendingIntent.getActivity(
                      this, 0, new Intent(this, MailActivity.class), PendingIntent.FLAG_IMMUTABLE);
              manager.notify(
                  p.getString("id"),
                  1,
                  new Notification.Builder(this, "mail")
                      .setContentTitle(p.getString("title"))
                      .setContentText(p.getString("body"))
                      .setSmallIcon(android.R.drawable.ic_dialog_email)
                      .setContentIntent(tap)
                      .setVisibility(Notification.VISIBILITY_PRIVATE)
                      .setAutoCancel(true)
                      .build());
            } else if (op.equals("save")) {
              export = new File(p.getString("path"));
              startActivityForResult(
                  new Intent(Intent.ACTION_CREATE_DOCUMENT)
                      .setType("application/octet-stream")
                      .addCategory(Intent.CATEGORY_OPENABLE)
                      .putExtra(Intent.EXTRA_TITLE, p.getString("name")),
                  SAVE);
            } else if (op.equals("tick")) {
              getWindow().getDecorView().performHapticFeedback(HapticFeedbackConstants.CONFIRM);
            } else form(p);
          } catch (Exception e) {
            toast("Could not open this action");
          }
        });
    return "";
  }

  private synchronized String secret(JSONObject p) throws Exception {
    SharedPreferences prefs = getSharedPreferences("accounts", MODE_PRIVATE);
    String name = p.getString("name");
    String action = p.getString("action");
    if (action.equals("delete")) {
      if (!prefs.edit().remove(name).commit()) throw new IOException();
      return "";
    }
    KeyStore ks = KeyStore.getInstance("AndroidKeyStore");
    ks.load(null);
    SecretKey key = (SecretKey) ks.getKey(ALIAS, null);
    Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
    if (action.equals("get")) {
      String record = prefs.getString(name, null);
      if (record == null) return null;
      byte[] bytes = Base64.decode(record, Base64.NO_WRAP);
      cipher.init(Cipher.DECRYPT_MODE, key, new GCMParameterSpec(128, bytes, 0, 12));
      cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
      return new String(cipher.doFinal(bytes, 12, bytes.length - 12), StandardCharsets.UTF_8);
    }
    if (key == null) {
      KeyGenerator gen = KeyGenerator.getInstance("AES", "AndroidKeyStore");
      gen.init(
          new KeyGenParameterSpec.Builder(
                  ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
              .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
              .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
              .build());
      key = gen.generateKey();
    }
    cipher.init(Cipher.ENCRYPT_MODE, key);
    cipher.updateAAD(name.getBytes(StandardCharsets.UTF_8));
    ByteArrayOutputStream bytes = new ByteArrayOutputStream();
    bytes.write(cipher.getIV());
    bytes.write(cipher.doFinal(p.getString("value").getBytes(StandardCharsets.UTF_8)));
    if (!prefs
        .edit()
        .putString(name, Base64.encodeToString(bytes.toByteArray(), Base64.NO_WRAP))
        .commit()) throw new IOException();
    return "";
  }

  private int dp(int n) {
    return Math.round(n * getResources().getDisplayMetrics().density);
  }

  private void toast(String text) {
    runOnUiThread(() -> Toast.makeText(this, text, Toast.LENGTH_SHORT).show());
  }

  // Keep span boundaries in Android's UTF-16 space. Rust receives runs of
  // text instead of offsets, so a surrogate pair can never shift a later run.
  private JSONArray runs(EditText field) throws JSONException {
    Editable body = field.getText();
    JSONArray spans = new JSONArray();
    for (int pos = 0; pos < body.length(); ) {
      int end = body.nextSpanTransition(pos, body.length(), StyleSpan.class);
      int flags = 0;
      for (StyleSpan span : body.getSpans(pos, end, StyleSpan.class)) flags |= span.getStyle();
      spans.put(
          new JSONObject()
              .put("text", body.subSequence(pos, end).toString())
              .put("bold", (flags & Typeface.BOLD) != 0)
              .put("italic", (flags & Typeface.ITALIC) != 0));
      pos = end;
    }
    return spans;
  }

  private void applyStyle(EditText field, int style) {
    int a = field.getSelectionStart(), b = field.getSelectionEnd();
    int start = Math.min(a, b), end = Math.max(a, b);
    if (start < 0 || start == end) {
      toast("Select message text first");
      return;
    }
    Editable body = field.getText();
    int exclusive = Editable.SPAN_EXCLUSIVE_EXCLUSIVE;
    if (style != 0) {
      body.setSpan(new StyleSpan(style), start, end, exclusive);
    } else {
      for (StyleSpan span : body.getSpans(start, end, StyleSpan.class)) {
        int left = body.getSpanStart(span), right = body.getSpanEnd(span);
        body.removeSpan(span);
        if (left < start) body.setSpan(new StyleSpan(span.getStyle()), left, start, exclusive);
        if (right > end) body.setSpan(new StyleSpan(span.getStyle()), end, right, exclusive);
      }
    }
  }

  private Button tool(String label, View.OnClickListener action) {
    Button b = new Button(this, null, android.R.attr.borderlessButtonStyle);
    b.setLayoutParams(new LinearLayout.LayoutParams(0, dp(48), 1));
    b.setTextColor(Color.rgb(255, 160, 100));
    b.setTextSize(14);
    b.setAllCaps(false);
    b.setText(label);
    b.setOnClickListener(action);
    return b;
  }

  private void form(JSONObject p) throws Exception {
    String op = p.getString("op");
    boolean compose = op.equals("compose");
    AlertDialog.Builder b =
        new AlertDialog.Builder(
            this, getResources().getIdentifier("MailSheet", "style", getPackageName()));
    b.setTitle(p.getString("title"));
    LinearLayout box = new LinearLayout(this);
    box.setOrientation(LinearLayout.VERTICAL);
    box.setPadding(dp(20), dp(12), dp(20), dp(8));
    ScrollView scroll =
        new ScrollView(this) {
          @Override
          protected void onMeasure(int width, int height) {
            // Reserve room for the dialog title and actions above the IME.
            int limit = getResources().getDisplayMetrics().heightPixels;
            WindowInsets insets = getRootWindowInsets();
            if (insets != null) {
              android.graphics.Insets safe =
                  insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.ime());
              limit -= safe.top + safe.bottom;
            }
            int max = Math.min(MeasureSpec.getSize(height), Math.max(dp(96), limit - dp(188)));
            super.onMeasure(width, MeasureSpec.makeMeasureSpec(max, MeasureSpec.AT_MOST));
          }
        };
    scroll.addView(box);
    b.setView(scroll);
    if (p.has("note")) {
      TextView note = new TextView(this);
      note.setText(p.getString("note"));
      note.setPadding(0, 0, 0, dp(10));
      box.addView(note);
      if (op.equals("inspect")) {
        note.setTextIsSelectable(true);
        note.setTextSize(16);
        JSONArray links = p.getJSONArray("links");
        for (int i = 0; i < links.length(); i++) {
          String url = links.getString(i);
          TextView link = new TextView(this);
          link.setText(url);
          link.setTextSize(15);
          link.setTextColor(Color.rgb(255, 160, 100));
          link.setPadding(0, dp(14), 0, dp(14));
          link.setOnClickListener(
              v -> {
                try {
                  startActivity(
                      new Intent(Intent.ACTION_VIEW, Uri.parse(url))
                          .addCategory(Intent.CATEGORY_BROWSABLE));
                } catch (ActivityNotFoundException e) {
                  toast("No browser available");
                }
              });
          box.addView(link);
        }
      }
    }
    JSONArray fields = p.optJSONArray("fields");
    Map<String, EditText> inputs = new LinkedHashMap<>();
    for (int i = 0; fields != null && i < fields.length(); i++) {
      String k = fields.getString(i);
      EditText edit = new EditText(this);
      edit.setHint(k);
      edit.setContentDescription(k);
      edit.setText(p.optString(k, ""));
      edit.setTextSize(16);
      edit.setBackgroundTintList(
          android.content.res.ColorStateList.valueOf(Color.rgb(115, 119, 133)));
      edit.setMinHeight(dp(50));
      boolean body = k.equals("Message") || k.equals("Signature");
      edit.setSingleLine(!body);
      if (body) {
        edit.setGravity(Gravity.TOP);
        edit.setMinLines(4);
        edit.setInputType(
            InputType.TYPE_CLASS_TEXT
                | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
      } else if (k.equals("App password")) {
        edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        edit.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
      } else if (Arrays.asList("To", "Cc", "Bcc", "Email").contains(k)) {
        edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS);
      }
      inputs.put(k, edit);
      box.addView(edit);
    }
    JSONObject response = new JSONObject().put("op", op);
    if (compose) {
      EditText body = inputs.get("Message");
      JSONArray styles = p.optJSONArray("runs");
      if (styles != null) {
        int pos = 0;
        for (int i = 0; i < styles.length(); i++) {
          JSONObject run = styles.getJSONObject(i);
          int end = pos + run.getString("text").length();
          int flags =
              (run.optBoolean("bold") ? Typeface.BOLD : 0)
                  | (run.optBoolean("italic") ? Typeface.ITALIC : 0);
          if (flags != 0 && end <= body.length())
            body.getText()
                .setSpan(new StyleSpan(flags), pos, end, Editable.SPAN_EXCLUSIVE_EXCLUSIVE);
          pos = end;
        }
      }
      LinearLayout tools = new LinearLayout(this);
      tools.addView(tool("Bold", v -> applyStyle(body, Typeface.BOLD)));
      tools.addView(tool("Italic", v -> applyStyle(body, Typeface.ITALIC)));
      tools.addView(tool("Plain", v -> applyStyle(body, 0)));
      box.addView(tools);
      attachments = p.getJSONArray("attachments");
      chips = new LinearLayout(this);
      chips.setOrientation(LinearLayout.VERTICAL);
      box.addView(chips);
      refreshFiles();
      Button add =
          tool(
              "Attach",
              v -> {
                if (!importing)
                  startActivityForResult(
                      new Intent(Intent.ACTION_OPEN_DOCUMENT)
                          .setType("*/*")
                          .addCategory(Intent.CATEGORY_OPENABLE),
                      PICK);
              });
      tools.addView(add);
      if (p.has("quote")) {
        TextView quote = new TextView(this);
        quote.setText(p.getString("quote"));
        quote.setVisibility(View.GONE);
        quote.setTextIsSelectable(true);
        Button show = new Button(this);
        show.setText("Show quoted text");
        show.setOnClickListener(
            v -> {
              boolean open = quote.getVisibility() == View.VISIBLE;
              quote.setVisibility(open ? View.GONE : View.VISIBLE);
              show.setText(open ? "Show quoted text" : "Hide quoted text");
            });
        box.addView(show);
        box.addView(quote);
      }
      if (!p.optBoolean("demo")) {
        Button later = new Button(this);
        later.setText("Schedule delivery");
        later.setOnClickListener(
            v -> {
              if (response.has("time")) {
                response.remove("time");
                later.setText("Schedule delivery");
                return;
              }
              Calendar c = Calendar.getInstance();
              c.add(Calendar.HOUR_OF_DAY, 1);
              new DatePickerDialog(
                      this,
                      (view, y, m, d) -> {
                        c.set(y, m, d);
                        new TimePickerDialog(
                                this,
                                (t, h, min) -> {
                                  c.set(Calendar.HOUR_OF_DAY, h);
                                  c.set(Calendar.MINUTE, min);
                                  try {
                                    response.put("time", c.getTimeInMillis());
                                  } catch (JSONException ignored) {
                                  }
                                  later.setText(
                                      "Clear delivery • "
                                          + java.text.DateFormat.getDateTimeInstance()
                                              .format(c.getTime()));
                                },
                                c.get(Calendar.HOUR_OF_DAY),
                                c.get(Calendar.MINUTE),
                                true)
                            .show();
                      },
                      c.get(Calendar.YEAR),
                      c.get(Calendar.MONTH),
                      c.get(Calendar.DAY_OF_MONTH))
                  .show();
            });
        box.addView(later);
      }
      if (!p.optBoolean("demo")) b.setNeutralButton("Save", null);
    }
    b.setPositiveButton(p.optString("accept", "OK"), null);
    b.setNegativeButton(compose ? "Close" : "Cancel", null);
    String initialFiles = compose ? attachments.toString() : "";
    String initialRuns = compose ? runs(inputs.get("Message")).toString() : "";
    AlertDialog dialog = b.create();
    dialog.setOnCancelListener(
        d -> {
          if (!compose) return;
          boolean changed = !attachments.toString().equals(initialFiles);
          try {
            changed |= !initialRuns.equals(runs(inputs.get("Message")).toString());
          } catch (JSONException ignored) {
          }
          for (Map.Entry<String, EditText> e : inputs.entrySet())
            changed |= !e.getValue().getText().toString().equals(p.optString(e.getKey(), ""));
          if (!changed) {
            submit("{\"op\":\"cancel\"}");
            return;
          }
          try {
            for (Map.Entry<String, EditText> e : inputs.entrySet())
              response.put(e.getKey(), e.getValue().getText().toString());
            submit(
                response
                    .put("runs", runs(inputs.get("Message")))
                    .put("attachments", attachments)
                    .put("send", false)
                    .toString());
          } catch (JSONException ignored) {
          }
        });
    Window w = dialog.getWindow();
    if (op.equals("add")) w.addFlags(WindowManager.LayoutParams.FLAG_SECURE);
    w.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    dialog.show();
    w.setLayout(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
    w.setGravity(Gravity.BOTTOM);
    android.graphics.drawable.GradientDrawable surface =
        new android.graphics.drawable.GradientDrawable();
    surface.setColor(Color.rgb(32, 35, 44));
    float r = dp(22);
    surface.setCornerRadii(new float[] {r, r, r, r, 0, 0, 0, 0});
    w.setBackgroundDrawable(surface);
    w.getDecorView().setPadding(0, 0, 0, dp(14));
    if (ValueAnimator.areAnimatorsEnabled()) {
      View decor = w.getDecorView();
      decor.setTranslationY(dp(72));
      decor.setAlpha(0);
      decor
          .animate()
          .translationY(0)
          .alpha(1)
          .setDuration(230)
          .setInterpolator(new android.view.animation.DecelerateInterpolator(2))
          .start();
    }
    for (int which : new int[] {-1, -2, -3}) {
      Button button = dialog.getButton(which);
      button.setTextColor(Color.rgb(255, 152, 91));
      button.setOnClickListener(
          v -> {
            if (importing) {
              toast("Wait for the attachment to finish copying");
              return;
            }
            if (which == -2) {
              dialog.cancel();
              return;
            }
            if (compose) {
              for (String key : new String[] {"To", "Cc", "Bcc"}) {
                EditText input = inputs.get(key);
                if (!validAddresses(input.getText().toString())) {
                  input.setError("Check this address");
                  input.requestFocus();
                  return;
                }
              }
              if (which == -1
                  && !p.optBoolean("demo")
                  && inputs.get("To").length() == 0
                  && inputs.get("Cc").length() == 0
                  && inputs.get("Bcc").length() == 0) {
                inputs.get("To").setError("Enter a recipient");
                return;
              }
            }
            try {
              for (Map.Entry<String, EditText> entry : inputs.entrySet())
                response.put(entry.getKey(), entry.getValue().getText().toString());
              if (compose)
                response
                    .put("runs", runs(inputs.get("Message")))
                    .put("attachments", attachments)
                    .put("send", which == -1 && !p.optBoolean("demo"));
              submit(response.toString());
              dialog.dismiss();
            } catch (JSONException e) {
              toast("Check your input");
            }
          });
    }
    if (!inputs.isEmpty()) {
      EditText first =
          inputs.get(
              compose && !inputs.get("To").getText().toString().isEmpty()
                  ? "Message"
                  : fields.getString(0));
      first.requestFocus();
      first.setSelection(first.length());
      first.postDelayed(
          () ->
              getSystemService(android.view.inputmethod.InputMethodManager.class)
                  .showSoftInput(first, 0),
          240);
      w.setSoftInputMode(
          WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
              | WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
    }
  }

  private void refreshFiles() {
    chips.removeAllViews();
    for (int i = 0; i < attachments.length(); i++) {
      int index = i;
      Button item = new Button(this);
      item.setText("Remove • " + attachments.optJSONObject(i).optString("filename"));
      item.setOnClickListener(
          v -> {
            attachments.remove(index);
            refreshFiles();
          });
      chips.addView(item);
    }
  }

  @Override
  protected void onActivityResult(int request, int result, Intent data) {
    super.onActivityResult(request, result, data);
    if (result != RESULT_OK
        || data == null
        || data.getData() == null
        || (request != SAVE && request != PICK)) return;
    Uri uri = data.getData();
    if (!"content".equals(uri.getScheme())) return;
    File source = export;
    JSONArray target = attachments;
    importing = true;
    new Thread(
            () -> {
              try {
                ContentResolver resolver = getContentResolver();
                if (request == SAVE) {
                  try (InputStream in = new FileInputStream(source);
                      OutputStream out = resolver.openOutputStream(uri, "wt")) {
                    byte[] buffer = new byte[32768];
                    int n;
                    while ((n = in.read(buffer)) != -1) out.write(buffer, 0, n);
                  }
                  toast("Attachment saved");
                  return;
                }
                String name = "attachment";
                try (android.database.Cursor c =
                    resolver.query(
                        uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
                  if (c != null && c.moveToFirst() && !c.isNull(0)) name = c.getString(0);
                }
                File dest = File.createTempFile("attachment-", ".bin", getFilesDir());
                try (InputStream in = resolver.openInputStream(uri);
                    OutputStream out = new FileOutputStream(dest)) {
                  byte[] buf = new byte[32768];
                  int count, total = 0;
                  while ((count = in.read(buf)) != -1) {
                    total += count;
                    if (total > 25 * 1024 * 1024) throw new IOException();
                    out.write(buf, 0, count);
                  }
                } catch (Exception e) {
                  dest.delete();
                  throw e;
                }
                JSONObject file =
                    new JSONObject()
                        .put("path", dest.getAbsolutePath())
                        .put("filename", name.replaceAll("[\\r\\n/\\\\]", "_"))
                        .put("size", dest.length())
                        .put(
                            "mime_type",
                            Objects.toString(resolver.getType(uri), "application/octet-stream"));
                runOnUiThread(
                    () -> {
                      if (target == attachments) {
                        target.put(file);
                        refreshFiles();
                      }
                    });
              } catch (Exception e) {
                toast("File could not be copied. Attachments must be under 25 MB.");
              } finally {
                runOnUiThread(() -> importing = false);
              }
            },
            "mail-files")
        .start();
  }
}
