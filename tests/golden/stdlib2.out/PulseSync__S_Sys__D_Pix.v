`timescale 1ns / 1ns
module PulseSync__S_Sys__D_Pix (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire x,
    output wire y
);
    reg toggle;
    initial toggle = 1'd0;
    reg last;
    initial last = 1'd0;
    wire _t4;
    wire _t7 = _t4 ^ last;
    wire _t1 = _t7;
    wire _t3 = toggle;
    wire _t6 = toggle ^ x;
    always @(posedge clk) begin
        if (rst) begin
            toggle <= 1'd0;
        end else begin
            toggle <= _t6;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            last <= 1'd0;
        end else begin
            last <= _t4;
        end
    end
    Sync2__S_Sys__D_Pix seen (.pclk(pclk), .prst(prst), .x(_t3), .y(_t4));
    assign y = _t1;
endmodule
