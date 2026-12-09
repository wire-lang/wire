// delay::<1, u<10>, Sys>  (<std>/root.wire)
`timescale 1ns / 1ns
module delay__N_1__T_u10__D_Sys (
    input wire clk,
    input wire [9:0] x,
    output wire [9:0] y
);
    reg [9:0] stages;
    always @(posedge clk) begin
        stages <= x;
    end
    assign y = stages;
endmodule
