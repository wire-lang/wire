// delay::<1, bool, Sys>  (<std>/root.wire)
`timescale 1ns / 1ns
module delay__N_1__T_bool__D_Sys (
    input wire clk,
    input wire x,
    output wire y
);
    reg stages;
    always @(posedge clk) begin
        stages <= x;
    end
    assign y = stages;
endmodule
