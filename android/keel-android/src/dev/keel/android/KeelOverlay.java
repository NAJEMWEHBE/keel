package dev.keel.android;

import android.content.Context;
import android.graphics.*;
import android.view.View;
import org.json.JSONArray;
import org.json.JSONException;

/** Render the shared HUD display list in screen pixels. The game surface
 * animates independently. Invalidate only when displayed metrics change. */
final class KeelOverlay extends View {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Typeface bold, black;
    private long nextRefresh;
    private String previous;
    private JSONArray commands;
    private final android.util.SparseArray<LinearGradient> fades = new android.util.SparseArray<>();

    @Override protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        fades.clear();
    }

    KeelOverlay(Context context) {
        super(context);
        bold = Typeface.createFromAsset(context.getAssets(), "keel-fonts/Cairo-Bold.ttf");
        black = Typeface.createFromAsset(context.getAssets(), "keel-fonts/Cairo-Black.ttf");
    }

    void refresh(long handle, long frameNanos) {
        if (getWidth() == 0 || getHeight() == 0 || frameNanos < nextRefresh) return;
        nextRefresh = frameNanos + 83_000_000L;
        String list = KeelNative.nativeOverlay(handle, getWidth(), getHeight());
        if (list == null || list.equals(previous)) return;
        try {
            commands = new JSONArray(list);
            previous = list;
            invalidate();
        } catch (JSONException e) {
            android.util.Log.e("keel", "Invalid overlay", e);
        }
    }

    private static int color(JSONArray c) throws JSONException {
        return Color.argb(c.getInt(3), c.getInt(0), c.getInt(1), c.getInt(2));
    }

    @Override protected void onDraw(Canvas canvas) {
        if (commands == null) return;
        try {
            for (int i = 0; i < commands.length(); i++) {
                JSONArray op = commands.getJSONArray(i);
                int x = op.getInt(1), y = op.getInt(2);
                switch (op.getString(0)) {
                    case "fade":
                        paint.setColor(Color.WHITE);
                        int top = x, bottom = y;
                        if (bottom <= top) break;
                        if (fades.get(top) == null) {
                            fades.put(top, new LinearGradient(0, top, 0, bottom, color(op.getJSONArray(3)),
                                    color(op.getJSONArray(4)), Shader.TileMode.CLAMP));
                        }
                        paint.setShader(fades.get(top));
                        canvas.drawRect(0, top, getWidth(), bottom, paint);
                        paint.setShader(null);
                        break;
                    case "rect":
                        paint.setColor(color(op.getJSONArray(5)));
                        canvas.drawRect(x, y, x + op.getInt(3), y + op.getInt(4), paint);
                        break;
                    case "text":
                        int width = op.getInt(3);
                        if (width <= 0) break;
                        float size = (float)op.getDouble(4);
                        paint.setTypeface(op.getBoolean(5) ? black : bold);
                        paint.setColor(color(op.getJSONArray(6)));
                        boolean right = op.getBoolean(7);
                        paint.setTextAlign(right ? Paint.Align.RIGHT : Paint.Align.LEFT);
                        String text = op.getString(8);
                        paint.setTextSize(size);
                        float measured = paint.measureText(text);
                        if (measured > width) paint.setTextSize(size * width / measured);
                        float baseline = y + (1.25f * size - paint.ascent() - paint.descent()) * .5f;
                        canvas.drawText(text, right ? x + width : x, baseline, paint);
                        break;
                }
            }
        } catch (JSONException e) {
            android.util.Log.e("keel", "Invalid HUD command", e);
        }
    }
}
