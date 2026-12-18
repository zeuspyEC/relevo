using System.Drawing.Drawing2D;
using System.Globalization;
using System.Runtime.InteropServices;

namespace Relevo;

/// <summary>Tipografías propias (Space Grotesk y JetBrains Mono, licencia OFL) embebidas en el exe.</summary>
internal static class FontKit
{
    [DllImport("gdi32.dll")]
    private static extern IntPtr AddFontMemResourceEx(IntPtr pbFont, uint cbFont, IntPtr pdv, out uint pcFonts);

    private static readonly System.Drawing.Text.PrivateFontCollection Fonts = new();
    private static readonly Dictionary<string, FontFamily> Families = new();

    static FontKit()
    {
        foreach (var file in new[] { "SpaceGrotesk-Medium", "SpaceGrotesk-Bold", "JetBrainsMono-Regular", "JetBrainsMono-Bold" })
        {
            try
            {
                using var st = OpenResource($"web/fonts/{file}.ttf");
                if (st is null) continue;
                var data = new byte[st.Length];
                st.ReadExactly(data);
                var ptr = Marshal.AllocCoTaskMem(data.Length); // se queda vivo mientras corre la app
                Marshal.Copy(data, 0, ptr, data.Length);
                Fonts.AddMemoryFont(ptr, data.Length);           // GDI+ (FontFamily)
                AddFontMemResourceEx(ptr, (uint)data.Length, IntPtr.Zero, out _); // GDI (TextRenderer, Label)
            }
            catch (Exception ex) { Log.Write("fuente " + file + ": " + ex.Message); }
        }
        foreach (var f in Fonts.Families) Families[f.Name] = f;
    }

    /// <summary>Abre un recurso embebido; MSBuild puede guardar las subcarpetas con «\\» en el nombre.</summary>
    public static Stream? OpenResource(string name)
    {
        var asm = System.Reflection.Assembly.GetExecutingAssembly();
        return asm.GetManifestResourceStream(name) ?? asm.GetManifestResourceStream(name.Replace('/', '\\'))
            ?? (name.IndexOf('/') is var i and > 0 ? asm.GetManifestResourceStream(name[..(i + 1)] + name[(i + 1)..].Replace('/', '\\')) : null);
    }

    public static Font Get(string family, float size, FontStyle style, string fallback)
    {
        try { if (Families.TryGetValue(family, out var f)) return new Font(f, size, style); }
        catch (ArgumentException) { /* estilo no disponible */ }
        return new Font(fallback, size, style);
    }
}

internal static class Theme
{
    // Negro profundo, celeste neón, azul eléctrico, blanco; rojo solo para límites y alertas.
    public static readonly Color Bg = Color.FromArgb(4, 6, 10);
    public static readonly Color Card = Color.FromArgb(10, 16, 27);
    public static readonly Color Card2 = Color.FromArgb(14, 22, 36);
    public static readonly Color CardHover = Color.FromArgb(18, 30, 50);
    public static readonly Color Border = Color.FromArgb(21, 35, 58);
    public static readonly Color Border2 = Color.FromArgb(30, 51, 82);
    public static readonly Color Text = Color.FromArgb(234, 246, 255);
    public static readonly Color Muted = Color.FromArgb(143, 166, 196);
    public static readonly Color Faint = Color.FromArgb(91, 112, 145);
    public static readonly Color Track = Color.FromArgb(21, 35, 58);
    public static readonly Color Cyan = Color.FromArgb(56, 225, 255);
    public static readonly Color Blue = Color.FromArgb(46, 107, 255);
    public static readonly Color Red = Color.FromArgb(255, 46, 85);
    public static readonly Color Accent = Cyan;
    public static readonly Color AccentHover = Color.FromArgb(130, 238, 255);
    public static readonly Color Good = Cyan;
    public static readonly Color Warn = Color.FromArgb(255, 181, 71);
    public static readonly Color Bad = Red;
    public static readonly Color Off = Faint;

    public static readonly Font Brand = FontKit.Get("Space Grotesk", 13f, FontStyle.Bold, "Segoe UI Semibold");
    public static readonly Font Title = FontKit.Get("Space Grotesk", 12f, FontStyle.Bold, "Segoe UI Semibold");
    public static readonly Font Bold = FontKit.Get("Space Grotesk", 9.75f, FontStyle.Bold, "Segoe UI Semibold");
    public static readonly Font Body = FontKit.Get("Space Grotesk", 9f, FontStyle.Regular, "Segoe UI");
    public static readonly Font Small = FontKit.Get("JetBrains Mono", 7.5f, FontStyle.Regular, "Consolas");
    public static readonly Font Label = FontKit.Get("JetBrains Mono", 7f, FontStyle.Bold, "Consolas");
    public static readonly Font Number = FontKit.Get("JetBrains Mono", 11f, FontStyle.Bold, "Consolas");

    /// <summary>Relleno degradado azul → celeste, como en la app del celular.</summary>
    public static LinearGradientBrush Neon(RectangleF r) =>
        new(new RectangleF(r.X - 1, r.Y, Math.Max(2, r.Width + 2), Math.Max(1, r.Height)), Blue, Cyan, LinearGradientMode.Horizontal);

    /// <summary>Halo suave alrededor de una forma (varios trazos con alfa decreciente).</summary>
    public static void Glow(Graphics g, GraphicsPath path, Color c, int strength = 4)
    {
        for (var i = strength; i >= 1; i--)
        {
            using var pen = new Pen(Color.FromArgb(14 + (strength - i) * 6, c), i * 2.2f) { LineJoin = LineJoin.Round };
            g.DrawPath(pen, path);
        }
    }

    public static Color ForPercent(double? p) =>
        p is null ? Off : p >= 90 ? Bad : p >= 70 ? Warn : Good;

    public static readonly CultureInfo Es = new("es-ES");

    public static string Ago(DateTimeOffset t)
    {
        var d = DateTimeOffset.Now - t;
        if (d.TotalSeconds < 60) return "hace unos segundos";
        if (d.TotalMinutes < 60) return $"hace {(int)d.TotalMinutes} min";
        if (d.TotalHours < 24) return $"hace {(int)d.TotalHours} h";
        return $"hace {(int)d.TotalDays} d";
    }

    public static string When(DateTimeOffset t)
    {
        var local = t.ToLocalTime();
        var today = DateTime.Today;
        if (local.Date == today) return "hoy " + local.ToString("HH:mm", Es);
        if (local.Date == today.AddDays(1)) return "mañana " + local.ToString("HH:mm", Es);
        return local.ToString("ddd d HH:mm", Es);
    }

    public static GraphicsPath Round(RectangleF r, float radius)
    {
        var p = new GraphicsPath();
        var d = Math.Min(radius * 2, Math.Min(r.Width, r.Height));
        if (d <= 0) { p.AddRectangle(r); return p; }
        p.AddArc(r.X, r.Y, d, d, 180, 90);
        p.AddArc(r.Right - d, r.Y, d, d, 270, 90);
        p.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
        p.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
        p.CloseFigure();
        return p;
    }
}

/// <summary>Tarjeta con esquinas redondeadas; con <see cref="Highlight"/> lleva borde celeste y riel luminoso.</summary>
internal sealed class Card : Panel
{
    [System.ComponentModel.DesignerSerializationVisibility(System.ComponentModel.DesignerSerializationVisibility.Hidden)]
    public bool Highlight { get; set; }

    public Card()
    {
        DoubleBuffered = true;
        BackColor = Theme.Bg;
        SetStyle(ControlStyles.ResizeRedraw, true);
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var s = DeviceDpi / 96f;
        var r = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
        using var path = Theme.Round(r, 12 * s);
        using (var fill = new LinearGradientBrush(new RectangleF(0, 0, Width, Math.Max(1, Height)), Theme.Card2, Theme.Card, LinearGradientMode.Vertical))
            g.FillPath(fill, path);
        using (var pen = new Pen(Highlight ? Color.FromArgb(115, Theme.Cyan) : Theme.Border))
            g.DrawPath(pen, path);
        if (Highlight)
        {
            var rail = new RectangleF(0, 14 * s, 3 * s, Height - 28 * s);
            using var rp = Theme.Round(rail, 1.5f * s);
            Theme.Glow(g, rp, Theme.Cyan, 3);
            using var rb = new SolidBrush(Theme.Cyan);
            g.FillPath(rb, rp);
        }
    }
}

/// <summary>Etiqueta transparente sobre las tarjetas.</summary>
internal sealed class TextLabel : Label
{
    public TextLabel(string text, Font font, Color color)
    {
        Text = text;
        Font = font;
        ForeColor = color;
        BackColor = Color.Transparent;
        AutoEllipsis = true;
        UseMnemonic = false;
    }
}

/// <summary>Marca de Relevo: dos barras inclinadas (el relevo) y un punto rojo (en vivo).</summary>
internal sealed class LogoMark : Control
{
    public LogoMark()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                 ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
        BackColor = Color.Transparent;
    }

    public static void Draw(Graphics g, RectangleF box, bool glow = true)
    {
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var k = Math.Min(box.Width, box.Height) / 64f;
        PointF P(float x, float y) => new(box.X + x * k, box.Y + y * k);
        using var a = new GraphicsPath(); a.AddPolygon([P(24, 12), P(34, 12), P(23, 52), P(13, 52)]);
        using var b = new GraphicsPath(); b.AddPolygon([P(39, 12), P(49, 12), P(38, 52), P(28, 52)]);
        if (glow) { Theme.Glow(g, a, Theme.Cyan, 4); Theme.Glow(g, b, Theme.Blue, 3); }
        using (var ca = new SolidBrush(Theme.Cyan)) g.FillPath(ca, a);
        using (var cb = new SolidBrush(Theme.Blue)) g.FillPath(cb, b);
        using var dot = new GraphicsPath(); dot.AddEllipse(P(46, 44).X, P(46, 44).Y, 8 * k, 8 * k);
        if (glow) Theme.Glow(g, dot, Theme.Red, 3);
        using var rd = new SolidBrush(Theme.Red); g.FillPath(rd, dot);
    }

    protected override void OnPaint(PaintEventArgs e) => Draw(e.Graphics, new RectangleF(0, 0, Width, Height));
}

/// <summary>Texto con espaciado ancho y halo, para el nombre de la app.</summary>
internal sealed class Wordmark : Control
{
    public Wordmark(string text)
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                 ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
        BackColor = Color.Transparent;
        Text = text;
        Font = Theme.Brand;
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.AntiAliasGridFit;
        var x = 0f;
        var spacing = Font.SizeInPoints * DeviceDpi / 72f * 0.28f;
        using var glow = new SolidBrush(Color.FromArgb(55, Theme.Cyan));
        using var main = new SolidBrush(Theme.Text);
        using var fmt = StringFormat.GenericTypographic;
        foreach (var ch in Text)
        {
            var str = ch.ToString();
            var w = g.MeasureString(str, Font, PointF.Empty, fmt).Width;
            for (var dx = -1; dx <= 1; dx++) for (var dy = -1; dy <= 1; dy++)
                g.DrawString(str, Font, glow, x + dx * 1.2f, 1 + dy * 1.2f, fmt);
            g.DrawString(str, Font, main, x, 1, fmt);
            x += w + spacing;
        }
    }
}

/// <summary>Interruptor de encendido/apagado.</summary>
internal sealed class ToggleSwitch : Control
{
    private bool _checked;
    public event EventHandler? CheckedChanged;

    public ToggleSwitch()
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                 ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
        BackColor = Color.Transparent;
        Cursor = Cursors.Hand;
    }

    [System.ComponentModel.DesignerSerializationVisibility(System.ComponentModel.DesignerSerializationVisibility.Hidden)]
    public bool Checked
    {
        get => _checked;
        set { if (_checked == value) return; _checked = value; Invalidate(); }
    }

    protected override void OnClick(EventArgs e)
    {
        base.OnClick(e);
        Checked = !Checked;
        CheckedChanged?.Invoke(this, EventArgs.Empty);
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var r = new RectangleF(3, 3, Width - 6, Height - 6);
        using var path = Theme.Round(r, r.Height / 2);
        if (_checked)
        {
            Theme.Glow(g, path, Theme.Cyan, 2);
            using var fill = Theme.Neon(r);
            g.FillPath(fill, path);
        }
        else
        {
            using var fill = new SolidBrush(Theme.Card);
            using var pen = new Pen(Theme.Border2, 1.5f);
            g.FillPath(fill, path);
            g.DrawPath(pen, path);
        }
        var k = r.Height - 6;
        var x = _checked ? r.Right - k - 3 : r.X + 3;
        using var knob = new SolidBrush(_checked ? Theme.Bg : Theme.Faint);
        g.FillEllipse(knob, x, r.Y + 3, k, k);
    }
}

/// <summary>Botón con estado hover. Primario: degradado neón; fantasma: solo borde.</summary>
internal sealed class PillButton : Control
{
    private bool _hover;
    [System.ComponentModel.DesignerSerializationVisibility(System.ComponentModel.DesignerSerializationVisibility.Hidden)]
    public bool Primary { get; set; }

    public PillButton(string text, bool primary = false)
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                 ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
        Text = text;
        Primary = primary;
        BackColor = Color.Transparent;
        Font = Theme.Bold;
        Cursor = Cursors.Hand;
    }

    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var r = new RectangleF(2.5f, 2.5f, Width - 5.5f, Height - 5.5f);
        using var path = Theme.Round(r, 8 * DeviceDpi / 96f);
        Color fg;
        if (Primary && Enabled)
        {
            if (_hover) Theme.Glow(g, path, Theme.Cyan, 2);
            using var fill = Theme.Neon(r);
            g.FillPath(fill, path);
            fg = Color.FromArgb(2, 16, 26);
        }
        else
        {
            using var fill = new SolidBrush(_hover && Enabled ? Theme.CardHover : Color.FromArgb(0, 0, 0, 0));
            using var pen = new Pen(_hover && Enabled ? Theme.Cyan : Theme.Border2);
            g.FillPath(fill, path);
            g.DrawPath(pen, path);
            fg = Enabled ? Theme.Text : Theme.Faint;
        }
        TextRenderer.DrawText(g, Text, Font, Rectangle.Round(r), fg,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
    }
}

/// <summary>Medidor: rótulo en mayúsculas, porcentaje grande, barra segmentada con brillo y hora de reinicio.</summary>
internal sealed class UsageBar : Control
{
    private readonly string _title;
    private readonly UsageWindow? _window;

    public UsageBar(string title, UsageWindow? window)
    {
        SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                 ControlStyles.UserPaint | ControlStyles.SupportsTransparentBackColor, true);
        BackColor = Color.Transparent;
        _title = title;
        _window = window;
    }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var s = DeviceDpi / 96f;
        var p = _window?.Effective;
        var color = Theme.ForPercent(p);

        var reset = _window is null || p is null ? "sin dato"
            : _window.HasReset ? "ya se reinició"
            : _window.ResetsAt is { } r ? "↻ " + Theme.When(r) : "";
        var pct = p is null ? "—" : $"{p:0}%";

        var textH = (int)(18 * s);
        TextRenderer.DrawText(g, _title.ToUpperInvariant(), Theme.Label, new Rectangle(0, 0, Width / 2, textH), Theme.Faint,
            TextFormatFlags.Left | TextFormatFlags.VerticalCenter);
        var pctSize = TextRenderer.MeasureText(g, pct, Theme.Number, Size.Empty, TextFormatFlags.NoPadding);
        TextRenderer.DrawText(g, pct, Theme.Number, new Rectangle(Width - pctSize.Width, 0, pctSize.Width, textH),
            p is null ? Theme.Faint : p >= 70 ? color : Theme.Text, TextFormatFlags.Right | TextFormatFlags.VerticalCenter | TextFormatFlags.NoPadding);
        TextRenderer.DrawText(g, reset, Theme.Small, new Rectangle(Width / 3, 0, Width - Width / 3 - pctSize.Width - (int)(8 * s), textH),
            Theme.Muted, TextFormatFlags.Right | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);

        // Barra de 20 segmentos.
        const int n = 20;
        var barY = textH + 5 * s;
        var barH = 5 * s;
        var gap = 2 * s;
        var segW = (Width - 1 - gap * (n - 1)) / n;
        var filled = p is null ? 0 : (int)Math.Round(Math.Min(100, p.Value) / 100.0 * n);
        if (p is > 0 && filled == 0) filled = 1;
        using var off = new SolidBrush(Theme.Track);
        for (var i = 0; i < n; i++)
        {
            var seg = new RectangleF(i * (segW + gap), barY, segW, barH);
            using var sp = Theme.Round(seg, 1.5f * s);
            if (i < filled)
            {
                var t = n == 1 ? 1 : i / (float)(n - 1);
                var c = p >= 70 ? color : Lerp(Theme.Blue, Theme.Cyan, t);
                Theme.Glow(g, sp, c, 1);
                using var b = new SolidBrush(c);
                g.FillPath(b, sp);
            }
            else g.FillPath(off, sp);
        }
    }

    private static Color Lerp(Color a, Color b, float t) =>
        Color.FromArgb((int)(a.R + (b.R - a.R) * t), (int)(a.G + (b.G - a.G) * t), (int)(a.B + (b.B - a.B) * t));
}

/// <summary>Íconos de la bandeja dibujados en tiempo de ejecución.</summary>
internal static class TrayIcons
{
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyIcon(IntPtr hIcon);

    private static IntPtr _lastHandle;

    /// <summary>Anillo neón con el uso de 5 h de la cuenta activa y la marca de Relevo al centro.</summary>
    public static Icon Make(double? percent, bool enabled)
    {
        const int size = 32;
        using var bmp = new Bitmap(size, size);
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.Clear(Color.Transparent);
            var rect = new RectangleF(3, 3, size - 6, size - 6);
            using (var bg = new SolidBrush(Theme.Bg))
                g.FillEllipse(bg, 0.5f, 0.5f, size - 1, size - 1);
            using (var track = new Pen(Theme.Border2, 4))
                g.DrawEllipse(track, rect);

            var color = !enabled ? Theme.Off : percent >= 90 ? Theme.Red : percent >= 70 ? Theme.Warn : Theme.Cyan;
            if (enabled && percent is > 0)
            {
                using var arc = new Pen(color, 4) { StartCap = LineCap.Round, EndCap = LineCap.Round };
                g.DrawArc(arc, rect, -90, (float)(360 * Math.Min(100, percent.Value) / 100.0));
            }
            // Dos barras del logo, en pequeño.
            using var mark = new SolidBrush(enabled ? Theme.Text : Theme.Off);
            g.FillPolygon(mark, [new PointF(13.5f, 10), new PointF(17, 10), new PointF(13, 22), new PointF(9.5f, 22)]);
            g.FillPolygon(mark, [new PointF(19, 10), new PointF(22.5f, 10), new PointF(18.5f, 22), new PointF(15, 22)]);
        }
        var h = bmp.GetHicon();
        var icon = (Icon)Icon.FromHandle(h).Clone();
        if (_lastHandle != IntPtr.Zero) DestroyIcon(_lastHandle);
        _lastHandle = h;
        return icon;
    }
}
