import requests

from shop.models import Order


def place(amount):
    order = Order(amount)
    notify(order.total())
    return order


def notify(total):
    payload = {"total": total}
    return requests.post("http://localhost/notify", json=payload)
