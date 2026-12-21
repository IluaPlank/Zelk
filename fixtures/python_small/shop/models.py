class Order:
    """Заказ покупателя."""

    def __init__(self, amount):
        self.amount = amount

    def total(self):
        return self.amount - self.discount()

    def discount(self):
        return round(self.amount * 0.05, 2)


class SpecialOrder(Order):
    def discount(self):
        return 0
