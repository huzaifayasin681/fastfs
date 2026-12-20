import 'package:flutter_test/flutter_test.dart';
import 'package:fastfs_companion/main.dart';

void main() {
  testWidgets('FastFS Companion renders 3-tab OLED Slate UI',
      (WidgetTester tester) async {
    await tester.pumpWidget(const FastFsCompanionApp());
    expect(find.text('FastFS'), findsOneWidget);
    expect(find.text('Send Files'), findsOneWidget);
    expect(find.text('Send Folder'), findsOneWidget);
    expect(find.text('Ubuntu Files'), findsWidgets);
  });
}
