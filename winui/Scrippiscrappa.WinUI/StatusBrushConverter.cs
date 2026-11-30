using Microsoft.UI;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Data;
using Microsoft.UI.Xaml.Media;
using Scrippiscrappa.WinUI.Models;

namespace Scrippiscrappa.WinUI;

public sealed class StatusBrushConverter : IValueConverter
{
    public object Convert(object value, Type targetType, object parameter, string language)
    {
        if (value is not CrawlLogRow row)
        {
            return NeutralBrush();
        }

        if (row.Outcome == "failed")
        {
            return ResourceBrush("SystemFillColorCriticalBrush", Colors.IndianRed);
        }

        if (row.Outcome == "skipped")
        {
            return ResourceBrush("SystemFillColorCautionBrush", Colors.Goldenrod);
        }

        return row.Status switch
        {
            >= 200 and < 300 => ResourceBrush("SystemFillColorSuccessBrush", Colors.MediumSeaGreen),
            >= 300 and < 400 => ResourceBrush("SystemFillColorCautionBrush", Colors.Goldenrod),
            >= 400 => ResourceBrush("SystemFillColorCriticalBrush", Colors.IndianRed),
            _ => NeutralBrush(),
        };
    }

    public object ConvertBack(object value, Type targetType, object parameter, string language)
    {
        throw new NotSupportedException();
    }

    private static object NeutralBrush()
    {
        return ResourceBrush("TextFillColorSecondaryBrush", Colors.Gray);
    }

    private static object ResourceBrush(string key, Windows.UI.Color fallbackColor)
    {
        if (Application.Current.Resources.TryGetValue(key, out var brush) && brush is Brush)
        {
            return brush;
        }

        return new SolidColorBrush(fallbackColor);
    }
}
