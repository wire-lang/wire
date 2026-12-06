`timescale 1ns / 1ns
module Parity__N_8 (
    input wire [7:0] a,
    output wire odd
);
    wire _t21 = a[0];
    wire _t22 = 1'b0 ^ _t21;
    wire _t23 = a[1];
    wire _t24 = _t22 ^ _t23;
    wire _t25 = a[2];
    wire _t26 = _t24 ^ _t25;
    wire _t27 = a[3];
    wire _t28 = _t26 ^ _t27;
    wire _t29 = a[4];
    wire _t30 = _t28 ^ _t29;
    wire _t31 = a[5];
    wire _t32 = _t30 ^ _t31;
    wire _t33 = a[6];
    wire _t34 = _t32 ^ _t33;
    wire _t35 = a[7];
    assign odd = _t34 ^ _t35;
endmodule
