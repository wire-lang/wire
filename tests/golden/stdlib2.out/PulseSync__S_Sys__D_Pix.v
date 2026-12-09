// PulseSync::<Sys, Pix>  (<std>/cdc.wire)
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
    initial toggle = 1'b0;
    reg last;
    initial last = 1'b0;
    wire seen_y;
    Sync2__S_Sys__D_Pix seen (.pclk(pclk), .prst(prst), .x(toggle), .y(seen_y));
    always @(posedge clk) begin
        if (rst) begin
            toggle <= 1'b0;
        end else begin
            toggle <= toggle ^ x;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            last <= 1'b0;
        end else begin
            last <= seen_y;
        end
    end
    assign y = seen_y ^ last;
endmodule
