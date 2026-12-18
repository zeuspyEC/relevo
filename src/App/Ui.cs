using System.Drawing.Drawing2D;
using System.Globalization;
using System.Runtime.InteropServices;

namespace ClaudeBandeja;

internal static class Theme
{
    public static readonly Color Bg = Color.FromArgb(24, 24, 27);
    public static readonly Color Card = Color.FromArgb(35, 35, 40);
    public static readonly Color CardHover = Color.FromArgb(44, 44, 50);
    public static readonly Color Border = Color.FromArgb(58, 58, 66);
    public static readonly Color Text = Color.FromArgb(244, 244, 245);
    public static readonly Color Muted = Color.FromArgb(161, 161, 170);
    public static readonly Color Track = Color.FromArgb(58, 58, 64);
    public static readonly Color Accent = Color.FromArgb(124, 156, 255);
    public static readonly Color AccentHover = Color.FromArgb(146, 174, 255);
    public static readonly Color Good = Color.FromArgb(63, 185, 122);
    public static readonly Color Warn = Color.FromArgb(229, 165, 10);
    public static readonly Color Bad = Color.FromArgb(229, 72, 77);
    public static readonly Color Off = Color.FromArgb(113, 113, 122);

    public static readonly Font Title = new("Segoe UI Semibold", 12f);
    public static readonly Font Bold = new("Segoe UI Semibold", 9.75f);
    public static readonly Font Body = new("Segoe UI", 9f);
    public static readonly Font Small = new("Segoe UI", 8.25f);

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

/// <summary>Tarjeta con esquinas redondeadas.</summary>
internal sealed class Card : Panel
{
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
        var r = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
        using var path = Theme.Round(r, 10 * DeviceDpi / 96f);
        using var fill = new SolidBrush(Theme.Card);
        using var pen = new Pen(Theme.Border);
        g.FillPath(fill, path);
        g.DrawPath(pen, path);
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
        var r = new RectangleF(1, 1, Width - 2, Height - 2);
        using var path = Theme.Round(r, r.Height / 2);
        using var fill = new SolidBrush(_checked ? Theme.Good : Theme.Track);
        g.FillPath(fill, path);
        var k = r.Height - 6;
        var x = _checked ? r.Right - k - 3 : r.X + 3;
        using var knob = new SolidBrush(Color.White);
        g.FillEllipse(knob, x, r.Y + 3, k, k);
    }
}

/// <summary>Botón plano con estado hover. Variante primaria (relleno) o fantasma (borde).</summary>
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
        Font = Theme.Body;
        Cursor = Cursors.Hand;
    }

    protected override void OnMouseEnter(EventArgs e) { _hover = true; Invalidate(); base.OnMouseEnter(e); }
    protected override void OnMouseLeave(EventArgs e) { _hover = false; Invalidate(); base.OnMouseLeave(e); }
    protected override void OnEnabledChanged(EventArgs e) { Invalidate(); base.OnEnabledChanged(e); }

    protected override void OnPaint(PaintEventArgs e)
    {
        var g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        var r = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
        using var path = Theme.Round(r, 7 * DeviceDpi / 96f);
        Color fg;
        if (Primary)
        {
            using var fill = new SolidBrush(!Enabled ? Theme.Track : _hover ? Theme.AccentHover : Theme.Accent);
            g.FillPath(fill, path);
            fg = Enabled ? Color.FromArgb(16, 18, 32) : Theme.Muted;
        }
        else
        {
            using var fill = new SolidBrush(_hover && Enabled ? Theme.CardHover : Color.FromArgb(0, 0, 0, 0));
            using var pen = new Pen(Theme.Border);
            g.FillPath(fill, path);
            g.DrawPath(pen, path);
            fg = Enabled ? Theme.Text : Theme.Muted;
        }
        TextRenderer.DrawText(g, Text, Font, Rectangle.Round(r), fg,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
    }
}

/// <summary>Barra de consumo: título a la izquierda, porcentaje y reinicio a la derecha.</summary>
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

        string detail;
        if (_window is null || p is null) detail = "sin dato";
        else if (_window.HasReset) detail = "0% · ya se reinició";
        else detail = $"{p:0}%" + (_window.ResetsAt is { } r ? " · reinicia " + Theme.When(r) : "");

        var textH = (int)(18 * s);
        TextRenderer.DrawText(g, _title, Theme.Body, new Rectangle(0, 0, Width / 2, textH), Theme.Muted,
            TextFormatFlags.Left | TextFormatFlags.VerticalCenter);
        TextRenderer.DrawText(g, detail, Theme.Body, new Rectangle(Width / 3, 0, Width - Width / 3, textH),
            p is null ? Theme.Muted : Theme.Text, TextFormatFlags.Right | TextFormatFlags.VerticalCenter);

        var barY = textH + 4 * s;
        var barH = 6 * s;
        var track = new RectangleF(0, barY, Width - 1, barH);
        using (var tp = Theme.Round(track, barH / 2))
        using (var tb = new SolidBrush(Theme.Track))
            g.FillPath(tb, tp);

        if (p is > 0)
        {
            var w = Math.Max(barH, (float)(track.Width * Math.Min(100, p.Value) / 100.0));
            using var fp = Theme.Round(new RectangleF(0, barY, w, barH), barH / 2);
            using var fb = new SolidBrush(Theme.ForPercent(p));
            g.FillPath(fb, fp);
        }
    }
}

/// <summary>Íconos de la bandeja dibujados en tiempo de ejecución.</summary>
internal static class TrayIcons
{
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool DestroyIcon(IntPtr hIcon);

    private static IntPtr _lastHandle;

    /// <summary>Anillo de progreso con el uso de 5 h de la cuenta activa.</summary>
    public static Icon Make(double? percent, bool enabled)
    {
        const int size = 32;
        using var bmp = new Bitmap(size, size);
        using (var g = Graphics.FromImage(bmp))
        {
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.Clear(Color.Transparent);
            var rect = new RectangleF(3, 3, size - 6, size - 6);
            using (var bg = new SolidBrush(Color.FromArgb(30, 30, 34)))
                g.FillEllipse(bg, 1, 1, size - 2, size - 2);
            using (var track = new Pen(Color.FromArgb(80, 80, 88), 5))
                g.DrawEllipse(track, rect);

            var color = enabled ? Theme.ForPercent(percent) : Theme.Off;
            if (enabled && percent is > 0)
            {
                using var arc = new Pen(color, 5) { StartCap = LineCap.Round, EndCap = LineCap.Round };
                g.DrawArc(arc, rect, -90, (float)(360 * Math.Min(100, percent.Value) / 100.0));
            }
            using var dot = new SolidBrush(color);
            g.FillEllipse(dot, size / 2f - 4, size / 2f - 4, 8, 8);
        }
        var h = bmp.GetHicon();
        var icon = (Icon)Icon.FromHandle(h).Clone();
        if (_lastHandle != IntPtr.Zero) DestroyIcon(_lastHandle);
        _lastHandle = h;
        return icon;
    }
}
