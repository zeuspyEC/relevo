using QRCoder;

namespace Relevo;

/// <summary>Ventana con el código QR para emparejar el celular (contiene la clave: no la compartas).</summary>
internal sealed class QrForm : Form
{
    public QrForm(string pairUrl)
    {
        Text = "Emparejar celular — Relevo";
        BackColor = Theme.Bg;
        ForeColor = Theme.Text;
        FormBorderStyle = FormBorderStyle.FixedDialog;
        MaximizeBox = MinimizeBox = false;
        StartPosition = FormStartPosition.CenterScreen;
        TopMost = true;
        AutoScaleMode = AutoScaleMode.Dpi;
        ClientSize = new Size(380, 520);

        using var gen = new QRCodeGenerator();
        using var data = gen.CreateQrCode(pairUrl, QRCodeGenerator.ECCLevel.M);
        var png = new PngByteQRCode(data).GetGraphic(10, Color.Black, Color.White, drawQuietZones: true);
        var img = Image.FromStream(new MemoryStream(png));

        Controls.Add(new LogoMark { Bounds = new Rectangle(20, 14, 34, 34) });
        Controls.Add(new Label
        {
            Text = "Escanéalo con la app Relevo",
            Font = Theme.Title, ForeColor = Theme.Text, BackColor = Color.Transparent,
            Bounds = new Rectangle(60, 18, 300, 28),
        });
        Controls.Add(new PictureBox
        {
            Image = img, SizeMode = PictureBoxSizeMode.Zoom,
            Bounds = new Rectangle(50, 58, 280, 280), BackColor = Color.White,
        });
        Controls.Add(new Label
        {
            Text = "¿Aún no tienes la app? Escanéalo con la cámara, abre el enlace y toca «Instalar» arriba. " +
                   "Luego, en la app, pulsa «Escanear QR de la PC».\n\n" +
                   "Tailscale debe estar conectado en el celular. El código lleva la clave de acceso: no lo compartas.",
            Font = Theme.Body, ForeColor = Theme.Muted, BackColor = Color.Transparent,
            Bounds = new Rectangle(20, 352, 340, 116),
        });
        var close = new PillButton("Cerrar", primary: true) { Bounds = new Rectangle(240, 474, 120, 32) };
        close.Click += (_, _) => Close();
        Controls.Add(close);
    }
}
