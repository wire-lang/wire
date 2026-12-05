`timescale 1ns / 1ns
module Sync2__S_Sys__D_Pix (
    input wire pclk,
    input wire prst,
    input wire x,
    output wire y
);
    reg first;
    initial first = 1'd0;
    reg second;
    initial second = 1'd0;
    wire _t1 = second;
    always @(posedge pclk) begin
        if (prst) begin
            first <= 1'd0;
            second <= 1'd0;
        end else begin
            first <= x;
            second <= first;
        end
    end
    assign y = _t1;
endmodule
