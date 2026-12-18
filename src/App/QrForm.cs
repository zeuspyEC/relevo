using QRCoder;

namespace ClaudeBandeja;

/// <summary>Ventana con el código QR para emparejar el celular (contiene la clave: no la compartas).</summary>
internal sealed class QrForm : Form
{
    public QrForm(string pairUrl)
    {
        Text = "Emparejar celular — Claude Remoto";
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

        Controls.Add(new Label
        {
            Text = "Escanéalo con la cámara del celular",
            Font = Theme.Title, ForeColor = Theme.Text,
            Bounds = new Rectangle(20, 16, 340, 28),
        });
        Controls.Add(new PictureBox
        {
            Image = img, SizeMode = PictureBoxSizeMode.Zoom,
            Bounds = new Rectangle(40, 52, 300, 300), BackColor = Color.White,
        });
        Controls.Add(new Label
        {
            Text = "Abre el enlace en Chrome y luego, en el menú ⋮, elige «Añadir a pantalla de inicio» para tenerla como app.\n\n" +
                   "El celular debe tener Tailscale conectado. Este código incluye la clave de acceso: no lo compartas.",
            Font = Theme.Body, ForeColor = Theme.Muted,
            Bounds = new Rectangle(20, 364, 340, 110),
        });
        var close = new PillButton("Cerrar", primary: true) { Bounds = new Rectangle(240, 474, 120, 32) };
        close.Click += (_, _) => Close();
        Controls.Add(close);
    }
}
